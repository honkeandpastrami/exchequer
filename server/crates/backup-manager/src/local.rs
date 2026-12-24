//! Backups on the local drive: a directory of dumps named
//! `exchequer-<UTC time>-v<schema>[-migration].dump`. The names say all there
//! is to know, so the directory is the only record: files moved in or
//! deleted by hand count as such.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use backup_client::{Backup, Reason};
use time::OffsetDateTime;
use time::format_description::FormatItem;
use time::macros::format_description;

use crate::retention::{self, Kept, Limits};

const STAMP: &[FormatItem<'_>] = format_description!("[year][month][day]T[hour][minute][second]Z");
const PARTIAL: &str = ".partial";

pub struct Local {
    dir: PathBuf,
    limits: Limits,
}

struct Entry {
    backup: Backup,
    before_migration: bool,
}

impl Local {
    pub fn new(dir: PathBuf, limits: Limits) -> Self {
        Self { dir, limits }
    }

    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// An empty file for a dump to fill, readable by its owner only. Under a
    /// temporary name until [`Self::keep`], so an unfinished one never looks
    /// like a backup.
    pub fn start(&self, at: OffsetDateTime, schema: i64, reason: Reason) -> io::Result<PathBuf> {
        let path = self
            .dir
            .join(format!("{}{PARTIAL}", name(at, schema, reason)));
        File::options()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        Ok(path)
    }

    /// Makes a finished dump a backup, once it's on the disk for good.
    pub fn keep(&self, partial: &Path) -> io::Result<Backup> {
        let file = partial
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(PARTIAL))
            .ok_or_else(|| io::Error::other("not a dump of ours"))?;
        let f = File::open(partial)?;
        f.sync_all()?;
        let bytes = f.metadata()?.len();
        fs::rename(partial, self.dir.join(file))?;
        File::open(&self.dir)?.sync_all()?;
        parse(file, bytes)
            .map(|e| e.backup)
            .ok_or_else(|| io::Error::other("misnamed dump"))
    }

    /// Every backup, newest first.
    fn entries(&self) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for f in fs::read_dir(&self.dir)? {
            let f = f?;
            if let Some(name) = f.file_name().to_str()
                && let Some(e) = parse(name, f.metadata()?.len())
            {
                out.push(e);
            }
        }
        out.sort_by(|a, b| b.backup.file.cmp(&a.backup.file));
        Ok(out)
    }

    pub fn list(&self) -> io::Result<Vec<Backup>> {
        Ok(self.entries()?.into_iter().map(|e| e.backup).collect())
    }

    /// Deletes what the limits don't keep; called only after a new backup,
    /// so failing ones never use up the good ones.
    pub fn expire(&self, now: OffsetDateTime) -> io::Result<()> {
        let entries = self.entries()?;
        let kept: Vec<Kept> = entries
            .iter()
            .map(|e| Kept {
                at: e.backup.at,
                bytes: e.backup.bytes,
                before_migration: e.before_migration,
            })
            .collect();
        for i in retention::expired(&kept, now, self.limits) {
            self.delete(&entries[i])?;
        }
        Ok(())
    }

    /// At startup: applies a size limit that was lowered, which may be what
    /// makes room on a full drive, and removes what a killed dump left.
    pub fn tidy(&self) -> io::Result<()> {
        for f in fs::read_dir(&self.dir)? {
            let f = f?;
            if let Some(n) = f.file_name().to_str()
                && let Some(dump) = n.strip_suffix(PARTIAL)
                && parse(dump, 0).is_some()
            {
                fs::remove_file(f.path())?;
            }
        }
        let entries = self.entries()?;
        let fit = retention::oversized(entries.iter().map(|e| e.backup.bytes), self.limits);
        for e in entries.iter().skip(fit) {
            self.delete(e)?;
        }
        Ok(())
    }

    fn delete(&self, e: &Entry) -> io::Result<()> {
        fs::remove_file(self.dir.join(&e.backup.file))?;
        tracing::info!(file = e.backup.file, "deleted an old backup");
        Ok(())
    }
}

fn name(at: OffsetDateTime, schema: i64, reason: Reason) -> String {
    let stamp = at.format(STAMP).expect("a UTC time formats");
    let suffix = if reason == Reason::Migration {
        "-migration"
    } else {
        ""
    };
    format!("exchequer-{stamp}-v{schema:04}{suffix}.dump")
}

fn parse(file: &str, bytes: u64) -> Option<Entry> {
    let rest = file.strip_prefix("exchequer-")?.strip_suffix(".dump")?;
    let (rest, before_migration) = match rest.strip_suffix("-migration") {
        Some(r) => (r, true),
        None => (rest, false),
    };
    let (stamp, schema) = rest.split_once("-v")?;
    if !schema.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let at = time::PrimitiveDateTime::parse(stamp, STAMP).ok()?;
    Some(Entry {
        backup: Backup {
            file: file.to_owned(),
            at: at.assume_utc(),
            bytes,
            schema: schema.parse().ok()?,
        },
        before_migration,
    })
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn names_round_trip() {
        let at = datetime!(2026-01-02 03:04:05 UTC);
        for (reason, want) in [
            (Reason::Import, "exchequer-20260102T030405Z-v0034.dump"),
            (
                Reason::Migration,
                "exchequer-20260102T030405Z-v0034-migration.dump",
            ),
        ] {
            let file = name(at, 34, reason);
            assert_eq!(file, want);
            let e = parse(&file, 7).unwrap();
            assert_eq!((e.backup.at, e.backup.schema), (at, 34));
            assert_eq!(e.before_migration, reason == Reason::Migration);
        }
        for other in [
            "notes.txt",
            "exchequer-20260102T030405Z-v0034.dump.partial",
            "exchequer-20260102T030405Z-v.dump",
            "exchequer-20260102T030405Z-v34x.dump",
            "exchequer-yesterday-v0034.dump",
        ] {
            assert!(parse(other, 0).is_none(), "{other}");
        }
    }
}
