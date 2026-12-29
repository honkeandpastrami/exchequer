//! Backups on the local drive: a directory of dumps named
//! `exchequer-<UTC time>-v<schema>-<release>[-migration].dump`, the release
//! being the last that ran on the database. The names say all there
//! is to know, so the directory is the only record: files moved in or
//! deleted by hand count as such.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use backup_client::{Backup, LOCAL, Reason};
use time::OffsetDateTime;
use time::format_description::FormatItem;
use time::macros::format_description;

use crate::retention::{self, Kept, Limits};

const STAMP: &[FormatItem<'_>] = format_description!("[year][month][day]T[hour][minute][second]Z");
/// What an unfinished file's name ends in.
pub const PARTIAL: &str = ".partial";
/// What an encrypted copy's name ends in, after its backup's.
pub const ENCRYPTED: &str = ".age";

pub struct Local {
    dir: PathBuf,
    limits: Limits,
    since: OffsetDateTime,
    /// The files made since then.
    made: Mutex<HashSet<String>>,
}

/// A backup, and what the limits need to know of it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub backup: Backup,
    pub before_migration: bool,
}

impl Entry {
    pub const fn kept(&self) -> Kept {
        Kept {
            at: self.backup.at,
            bytes: self.backup.bytes,
            before_migration: self.before_migration,
        }
    }
}

impl Local {
    pub fn new(dir: PathBuf, limits: Limits, since: OffsetDateTime) -> Self {
        Self {
            dir,
            limits,
            since,
            made: Mutex::default(),
        }
    }

    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// An empty file for a dump to fill, readable by its owner only. Under a
    /// temporary name until [`Self::keep`], so an unfinished one never looks
    /// like a backup.
    pub fn start(
        &self,
        at: OffsetDateTime,
        schema: i64,
        release: Option<&str>,
        reason: Reason,
    ) -> io::Result<PathBuf> {
        let path = self
            .dir
            .join(format!("{}{PARTIAL}", name(at, schema, release, reason)));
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
        self.made
            .lock()
            .expect("not poisoned")
            .insert(file.to_owned());
        fs::rename(partial, self.dir.join(file))?;
        File::open(&self.dir)?.sync_all()?;
        parse(file, bytes)
            .map(|e| e.backup)
            .ok_or_else(|| io::Error::other("misnamed dump"))
    }

    /// Every backup, newest first.
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        entries(&self.dir)
    }

    pub fn list(&self) -> io::Result<Vec<Backup>> {
        Ok(self.entries()?.into_iter().map(|e| e.backup).collect())
    }

    /// Whether something else made one of `backups` since this started: the
    /// old `exchequer-backup` container, still on its timer. Files copied in
    /// by hand keep their older dates.
    pub fn others(&self, backups: &[Backup]) -> bool {
        let made = self.made.lock().expect("not poisoned");
        backups
            .iter()
            .any(|b| b.at > self.since && !made.contains(&b.file))
    }

    /// Deletes what the limits don't keep; called only after a new backup,
    /// so failing ones never use up the good ones.
    pub fn expire(&self, now: OffsetDateTime) -> io::Result<()> {
        let entries = self.entries()?;
        let kept: Vec<Kept> = entries.iter().map(Entry::kept).collect();
        for i in retention::expired(&kept, now, self.limits) {
            self.delete(&entries[i])?;
        }
        Ok(())
    }

    /// At startup: applies a size limit that was lowered, which may be what
    /// makes room on a full drive, and removes what a killed dump or
    /// encryption left.
    pub fn tidy(&self) -> io::Result<()> {
        for f in fs::read_dir(&self.dir)? {
            let f = f?;
            if let Some(n) = f.file_name().to_str()
                && let Some(dump) = n.strip_suffix(PARTIAL)
                && parse(dump.strip_suffix(ENCRYPTED).unwrap_or(dump), 0).is_some()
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

/// Every backup in `dir`, newest first.
pub fn entries(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for f in fs::read_dir(dir)? {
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

fn name(at: OffsetDateTime, schema: i64, release: Option<&str>, reason: Reason) -> String {
    let stamp = at.format(STAMP).expect("a UTC time formats");
    let suffix = if reason == Reason::Migration {
        "-migration"
    } else {
        ""
    };
    let release = release
        .filter(|r| is_release(r))
        .map(|r| format!("-{r}"))
        .unwrap_or_default();
    format!("exchequer-{stamp}-v{schema:04}{release}{suffix}.dump")
}

/// Whether it can be part of a file's name: `4.0.0`, `4.0.1-dev.2+g1a2b3c4`.
fn is_release(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_digit())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
}

/// The backup a file's name describes.
pub fn named(file: &str) -> Option<Backup> {
    parse(file, 0).map(|e| e.backup)
}

pub fn parse(file: &str, bytes: u64) -> Option<Entry> {
    let rest = file.strip_prefix("exchequer-")?.strip_suffix(".dump")?;
    let (rest, before_migration) = match rest.strip_suffix("-migration") {
        Some(r) => (r, true),
        None => (rest, false),
    };
    let (stamp, rest) = rest.split_once("-v")?;
    let (schema, release) = match rest.split_once('-') {
        Some((s, r)) if is_release(r) => (s, Some(r.to_owned())),
        Some(_) => return None,
        None => (rest, None),
    };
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
            release,
            location: LOCAL.to_owned(),
        },
        before_migration,
    })
}

#[cfg(test)]
mod tests;
