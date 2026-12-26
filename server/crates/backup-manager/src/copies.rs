//! Copies of the backups in Azure, encrypted so that only the household's
//! passkeys can open them. After a backup, the newest one is copied, at most
//! one a day; a failed copy is tried again until it works. Nothing here can
//! fail or delay a local backup.

use std::fs::{self, File};
use std::io;
use std::iter;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use age::pq::Recipient;
use age::{DecryptError, Decryptor, Encryptor};
use backup_client::{Backup, Client, CopyFailed, keys};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::Notify;

use crate::azure::{Blob, Container, Deleted};
use crate::dump::Postgres;
use crate::local::{self, ENCRYPTED, Entry, PARTIAL};
use crate::retention::{self, Kept, Limits};
use crate::{Partial, openings, setting};

/// The least time between the backups copied.
const EVERY: time::Duration = time::Duration::days(1);
/// How long after a failure the next try is; it doubles up to `MAX_RETRY`.
const RETRY: time::Duration = time::Duration::minutes(10);
const MAX_RETRY: time::Duration = time::Duration::hours(12);
/// How often the wall clock is looked at while waiting: a timer stops while
/// the host sleeps.
const LOOK: Duration = Duration::from_secs(30);
/// What was last known of the copies, kept next to the backups: Azure may not
/// be reachable after a restart.
const STATE_FILE: &str = ".azure.json";

pub struct Copies {
    dir: PathBuf,
    /// The error, if the settings are wrong: shown like any failure.
    azure: Result<Azure, String>,
    limits: Limits,
    state: Mutex<State>,
    asked: Notify,
}

struct Azure {
    container: Container,
}

impl Azure {
    /// `None` if nothing about Azure is set.
    fn from_env() -> Option<Result<Self, String>> {
        let set = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        if set("EXCHEQUER_BACKUP_AZURE_URL").is_some() {
            return Some(Err(
                "EXCHEQUER_BACKUP_AZURE_URL is set; use EXCHEQUER_BACKUP_AZURE_URL_FILE".to_owned(),
            ));
        }
        let file = set("EXCHEQUER_BACKUP_AZURE_URL_FILE")?;
        Some(
            fs::read_to_string(&file)
                .map_err(|e| format!("can't read EXCHEQUER_BACKUP_AZURE_URL_FILE ({file}): {e}"))
                .and_then(|link| Container::new(&link))
                .map(|container| Self { container }),
        )
    }

    /// The copies there, newest first.
    fn copies(&self) -> Result<Vec<Entry>, String> {
        let location = self.container.location();
        let mut all: Vec<Entry> = self
            .container
            .list()?
            .into_iter()
            .filter_map(|Blob { name, bytes }| entry(&name, bytes, &location))
            .collect();
        all.sort_by(|a, b| b.backup.file.cmp(&a.backup.file));
        Ok(all)
    }

    /// Writes the backup that `file` is a copy of to `to`, opened with a
    /// passkey's `secret`.
    fn fetch(&self, file: &str, secret: &str, to: &mut impl io::Write) -> Result<(), String> {
        let identity = keys::identity(secret).ok_or("the passkey gave no secret")?;
        let copy = self.container.get(&format!("{file}{ENCRYPTED}"))?;
        let mut plain = Decryptor::new(copy)
            .and_then(|d| d.decrypt(iter::once(&identity as &dyn age::Identity)))
            .map_err(|e| match e {
                DecryptError::NoMatchingKeys => "that passkey can't open this backup".to_owned(),
                e => format!("can't open the backup: {e}"),
            })?;
        io::copy(&mut plain, to)
            .and_then(|_| to.flush())
            .map_err(|e| format!("can't download the backup: {e}"))
    }
}

/// Prints the names of the backups in Azure, newest first.
pub fn print_all() -> Result<(), String> {
    for e in from_env()?.copies()? {
        let file = e.backup.file;
        println!("{}", file.strip_suffix(ENCRYPTED).unwrap_or(&file));
    }
    Ok(())
}

/// Writes a backup in Azure to the standard output, once someone has opened it
/// with a passkey on `site`, the web app's address.
pub async fn fetch(manager: &Client, file: &str, site: &str) -> Result<(), String> {
    let azure = from_env()?;
    let name = format!("{file}{ENCRYPTED}");
    if !azure.copies()?.iter().any(|c| c.backup.file == name) {
        return Err(format!("{file} isn't in Azure"));
    }
    let mut opening = manager.start_opening().await.map_err(|e| e.to_string())?;
    eprintln!(
        "To open the backup, use your passkey here, in the next {} minutes:\n{}/#/open-backup/{}",
        openings::LIFE.as_secs() / 60,
        site.trim_end_matches('/'),
        opening.code
    );
    let secret = loop {
        if let Some(s) = opening.secret {
            break s;
        }
        opening = manager
            .opening(&opening.code)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("nobody used a passkey in time")?;
    };
    eprintln!("Opened. Downloading…");
    azure.fetch(file, &secret, &mut io::stdout().lock())
}

fn from_env() -> Result<Azure, String> {
    Azure::from_env().unwrap_or_else(|| Err("Azure isn't set up".to_owned()))
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct State {
    location: String,
    /// The copies' names and sizes, newest first.
    copies: Vec<(String, u64)>,
    failure: Option<CopyFailed>,
    keeps_deleted: bool,
}

/// What's left to do after a look.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// The newest backup is copied.
    Nothing,
    /// It's to be copied then.
    Copy(OffsetDateTime),
}

impl Copies {
    /// `None` if nothing about Azure is set.
    pub fn from_env(dir: &Path) -> Option<Self> {
        let azure = Azure::from_env()?;
        let limits = || -> Result<Limits, String> {
            Ok(Limits {
                max_age_days: setting("EXCHEQUER_BACKUP_AZURE_MAX_AGE_DAYS", 365)?,
                max_bytes: u64::from(setting("EXCHEQUER_BACKUP_AZURE_MAX_SIZE_GB", 10)?)
                    * 1_000_000_000,
            })
        };
        let shown = limits().unwrap_or(Limits {
            max_age_days: 365,
            max_bytes: 10_000_000_000,
        });
        Some(Self::new(
            dir,
            azure.and_then(|a| limits().map(|_| a)),
            shown,
        ))
    }

    fn new(dir: &Path, azure: Result<Azure, String>, limits: Limits) -> Self {
        let mut state: State = fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        match &azure {
            Ok(a) => {
                let location = a.container.location();
                if state.location != location {
                    state = State {
                        location,
                        ..State::default()
                    };
                }
            }
            Err(error) => {
                tracing::error!(error, "can't copy backups to Azure");
                state.failure = Some(CopyFailed {
                    at: OffsetDateTime::now_utc(),
                    error: error.clone(),
                });
            }
        }
        if state.location.is_empty() {
            "azure".clone_into(&mut state.location);
        }
        Self {
            dir: dir.to_owned(),
            azure,
            limits,
            state: Mutex::new(state),
            asked: Notify::new(),
        }
    }

    /// There's a new backup, or a new passkey to encrypt to.
    pub fn ask(&self) {
        self.asked.notify_one();
    }

    /// Copies what's asked for; returns only if the settings are wrong.
    pub async fn run(self: Arc<Self>, postgres: Postgres) {
        if self.azure.is_err() {
            return;
        }
        let mut retry = RETRY;
        loop {
            let this = self.clone();
            let now = OffsetDateTime::now_utc();
            let done = match postgres.backup_keys().await {
                Ok(keys) => {
                    let keys: Vec<_> = keys.iter().filter_map(|k| keys::recipient(k)).collect();
                    tokio::task::spawn_blocking(move || this.look(now, &keys))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                }
                Err(e) => Err(format!("can't read the passkeys' keys: {e}")),
            };
            let until = match done {
                Ok(next) => {
                    self.update(|s| s.failure = None);
                    retry = RETRY;
                    match next {
                        Next::Nothing => None,
                        Next::Copy(at) => Some(at),
                    }
                }
                Err(error) => {
                    tracing::error!(error, "can't copy the newest backup to Azure");
                    let at = OffsetDateTime::now_utc();
                    self.update(|s| s.failure = Some(CopyFailed { at, error }));
                    let next = at + retry;
                    retry = MAX_RETRY.min(retry * 2);
                    Some(next)
                }
            };
            self.wait(until).await;
        }
    }

    /// Until then, or until there's a new backup.
    async fn wait(&self, until: Option<OffsetDateTime>) {
        let Some(until) = until else {
            return self.asked.notified().await;
        };
        while let Ok(left) = Duration::try_from(until - OffsetDateTime::now_utc())
            && !left.is_zero()
        {
            tokio::select! {
                () = tokio::time::sleep(left.min(LOOK)) => {}
                () = self.asked.notified() => return,
            }
        }
    }

    /// Copies the newest backup if it's time, and applies the limits.
    /// Without `keys` nobody could open a copy, so none is made: the server says so.
    fn look(&self, now: OffsetDateTime, keys: &[Recipient]) -> Result<Next, String> {
        let azure = self.azure.as_ref().map_err(Clone::clone)?;
        let mut copies = self.refresh(azure)?;
        let Some(newest) = local::entries(&self.dir)
            .map_err(|e| format!("can't read the backup directory: {e}"))?
            .into_iter()
            .next()
        else {
            return Ok(Next::Nothing);
        };
        if let Some(last) = copies.first().map(|c| c.backup.at)
            && last < newest.backup.at
            && last + EVERY > now
        {
            return Ok(Next::Copy(last + EVERY));
        }
        if keys.is_empty() {
            return Ok(Next::Nothing);
        }
        if copies
            .first()
            .is_none_or(|c| c.backup.at < newest.backup.at)
        {
            let name = format!("{}{ENCRYPTED}", newest.backup.file);
            let encrypted = Partial(self.dir.join(format!("{name}{PARTIAL}")));
            encrypt(&self.dir.join(&newest.backup.file), &encrypted.0, keys)
                .map_err(|e| format!("can't encrypt the backup: {e}"))?;
            let file = File::open(&encrypted.0).map_err(|e| e.to_string())?;
            let bytes = file.metadata().map_err(|e| e.to_string())?.len();
            self.make_room(azure, &copies, bytes)?;
            let keeps_deleted = azure.container.put(&name, &file)?;
            self.update(|s| s.keeps_deleted = keeps_deleted);
            copies = self.refresh(azure)?;
            if !copies
                .iter()
                .any(|c| c.backup.file == name && c.backup.bytes == bytes)
            {
                return Err("Azure doesn't list the copy it just took".to_owned());
            }
            tracing::info!(file = name, bytes, "copied to Azure");
        }
        // Only now that the newest is there.
        let kept: Vec<Kept> = copies.iter().map(Entry::kept).collect();
        let mut deleted = false;
        for i in retention::expired(&kept, now, self.limits) {
            let file = &copies[i].backup.file;
            // A locked one goes once its lock ends.
            if azure.container.delete(file)? == Deleted::Gone {
                tracing::info!(file, "deleted an old copy from Azure");
                deleted = true;
            }
        }
        if deleted {
            self.refresh(azure)?;
        }
        Ok(Next::Nothing)
    }

    /// Deletes the oldest copies until `bytes` more fit the size limit, which
    /// is never passed. Not the newest: the upload may yet fail.
    fn make_room(&self, azure: &Azure, copies: &[Entry], bytes: u64) -> Result<(), String> {
        let sizes = copies.iter().map(|c| c.backup.bytes);
        let mut total = sizes.sum::<u64>().saturating_add(bytes);
        for c in copies.iter().skip(1).rev() {
            if total <= self.limits.max_bytes {
                break;
            }
            if azure.container.delete(&c.backup.file)? == Deleted::Locked {
                return Err(
                    "over the size limit in Azure, and the oldest copy there is still locked"
                        .to_owned(),
                );
            }
            tracing::info!(file = c.backup.file, "deleted an old copy from Azure");
            total -= c.backup.bytes;
        }
        if total > self.limits.max_bytes {
            return Err("the size limit in Azure is too small for two copies".to_owned());
        }
        Ok(())
    }

    /// The copies in Azure now, newest first.
    fn refresh(&self, azure: &Azure) -> Result<Vec<Entry>, String> {
        let copies = azure.copies()?;
        self.update(|s| {
            s.copies = copies
                .iter()
                .map(|c| (c.backup.file.clone(), c.backup.bytes))
                .collect();
        });
        Ok(copies)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().expect("not poisoned");
        change(&mut state);
        // On a full drive this fails; it's still in memory.
        if let Ok(json) = serde_json::to_vec(&*state)
            && let Err(e) = fs::write(self.dir.join(STATE_FILE), json)
        {
            tracing::warn!(error = %e, "can't record the state of the copies");
        }
    }

    /// The copies last seen, newest first.
    fn entries(&self) -> Vec<Entry> {
        let s = self.state.lock().expect("not poisoned");
        s.copies
            .iter()
            .filter_map(|(name, bytes)| entry(name, *bytes, &s.location))
            .collect()
    }

    pub fn list(&self) -> Vec<Backup> {
        self.entries().into_iter().map(|e| e.backup).collect()
    }

    /// With the backups on the local drive, newest first.
    pub fn status(&self, local: &[Backup]) -> backup_client::Copies {
        let all = self.list();
        let newest = all.first().cloned();
        let last = newest.as_ref().map(|b| b.at);
        let s = self.state.lock().expect("not poisoned").clone();
        backup_client::Copies {
            location: s.location,
            count: all.len() as u64,
            bytes: all.iter().map(|b| b.bytes).sum(),
            max_age_days: self.limits.max_age_days,
            max_bytes: self.limits.max_bytes,
            failure: s.failure,
            waiting_since: local
                .iter()
                .map(|b| b.at)
                .take_while(|at| last.is_none_or(|l| *at > l))
                .last(),
            keeps_deleted: s.keeps_deleted,
            link_expires: self.azure.as_ref().ok().and_then(|a| a.container.expires()),
            newest,
        }
    }
}

/// The copy a blob's name describes.
fn entry(name: &str, bytes: u64, location: &str) -> Option<Entry> {
    let mut e = local::parse(name.strip_suffix(ENCRYPTED)?, bytes)?;
    name.clone_into(&mut e.backup.file);
    location.clone_into(&mut e.backup.location);
    Some(e)
}

/// Writes `from`, encrypted to `keys`, to `to`; only its owner can read either.
fn encrypt(from: &Path, to: &Path, keys: &[Recipient]) -> io::Result<()> {
    let out = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(to)?;
    let mut writer = Encryptor::with_recipients(keys.iter().map(|k| k as &dyn age::Recipient))
        .map_err(io::Error::other)?
        .wrap_output(out)?;
    io::copy(&mut File::open(from)?, &mut writer)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests;
