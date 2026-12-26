//! Whether two dumps hold the same data (design §14.2), from the rows
//! `pg_restore` prints: the same ones in every table, in any order, ignoring
//! what the app writes about itself. A table that isn't listed here counts.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Tables that don't count.
const IGNORED: &[&str] = &[
    // What happened, and what's kept to undo it.
    "audit_log",
    "deleted_row",
    "undone_op",
    "upgrade",
    "upgrade_migration",
    "upgrade_row",
    "installation",
    // Sign-ins.
    "agent",
    "agent_code",
    "agent_secret",
    "api_token",
    "auth_ceremony",
    "device_sign_in",
    "invite",
    "token_session",
    // Requests.
    "idempotency_key",
];

/// Columns that don't count: every sign-in writes them.
const IGNORED_COLUMNS: &[(&str, &[&str])] = &[("passkey", &["credential", "last_used_at"])];

/// A dump's rows, by table and its columns. Each table's are counted and
/// their hashes added up, so their order doesn't matter.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Data(BTreeMap<String, Rows>);

#[derive(Debug, Default, PartialEq, Eq)]
struct Rows {
    count: u64,
    sum: [u64; 4],
}

impl Rows {
    fn add(&mut self, row: &[u8], skipped: &[usize]) {
        let mut hash = Sha256::new();
        for (i, value) in row.split(|b| *b == b'\t').enumerate() {
            if !skipped.contains(&i) {
                hash.update(value);
                hash.update(b"\t");
            }
        }
        let hash = hash.finalize();
        for (sum, part) in self.sum.iter_mut().zip(hash.as_chunks::<8>().0) {
            *sum = sum.wrapping_add(u64::from_le_bytes(*part));
        }
        self.count += 1;
    }
}

impl Data {
    /// Reads `pg_restore --data-only`'s script: for each table, a `COPY`
    /// line, a line per row, and `\.`.
    pub async fn read(mut script: impl AsyncBufRead + Unpin) -> std::io::Result<Self> {
        let mut data = Self::default();
        let mut line = Vec::new();
        while next(&mut script, &mut line).await? {
            let Some((table, columns)) = copied(&line) else {
                continue;
            };
            let ignored = IGNORED.contains(&table.as_str());
            let skipped = skipped(&table, &columns);
            let mut rows = Rows::default();
            loop {
                if !next(&mut script, &mut line).await? {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                if line == b"\\." {
                    break;
                }
                if !ignored {
                    rows.add(&line, &skipped);
                }
            }
            if !ignored {
                data.0
                    .insert(format!("{table} ({})", columns.join(", ")), rows);
            }
        }
        Ok(data)
    }
}

/// The next line, without its end; false after the last.
async fn next(
    script: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> std::io::Result<bool> {
    line.clear();
    let read = script.read_until(b'\n', line).await?;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(read > 0)
}

/// The table and columns of `COPY public.party (id, name) FROM stdin;`.
fn copied(line: &[u8]) -> Option<(String, Vec<String>)> {
    let line = std::str::from_utf8(line).ok()?;
    let copy = line.strip_prefix("COPY ")?.strip_suffix(") FROM stdin;")?;
    let (table, columns) = copy.split_once(" (")?;
    let table = table.strip_prefix("public.").unwrap_or(table);
    let name = |s: &str| s.trim_matches('"').to_owned();
    Some((name(table), columns.split(", ").map(name).collect()))
}

/// Which of the table's columns don't count, by position.
fn skipped(table: &str, columns: &[String]) -> Vec<usize> {
    let ignored = IGNORED_COLUMNS
        .iter()
        .find(|(t, _)| *t == table)
        .map_or(&[][..], |(_, c)| c);
    (0..columns.len())
        .filter(|&i| ignored.contains(&columns[i].as_str()))
        .collect()
}

#[cfg(test)]
mod tests;
