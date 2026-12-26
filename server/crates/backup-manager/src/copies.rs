//! Encrypted copies of the backups in Azure (design §14.2). After a backup,
//! the newest one is copied, at most one a day; a failed copy is tried again
//! until it works. Nothing here can fail or delay a local backup.

use std::fs::{self, File};
use std::io;
use std::iter;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use backup_client::{Backup, CopyFailed};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::Notify;

use crate::azure::{Blob, Container, Deleted};
use crate::local::{self, ENCRYPTED, Entry, PARTIAL};
use crate::retention::{self, Kept, Limits};
use crate::{Partial, setting};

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

/// An age public key, of either kind `age-keygen` makes.
type PublicKey = Box<dyn age::Recipient + Send + Sync>;

struct Azure {
    container: Container,
    key: PublicKey,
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
        let set = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        let names = [
            "EXCHEQUER_BACKUP_AZURE_URL",
            "EXCHEQUER_BACKUP_AZURE_URL_FILE",
            "EXCHEQUER_BACKUP_AZURE_PUBLIC_KEY",
        ];
        let [plain, link, key] = names.map(set);
        if plain.is_none() && link.is_none() && key.is_none() {
            return None;
        }
        let limits = || -> Result<Limits, String> {
            Ok(Limits {
                max_age_days: setting("EXCHEQUER_BACKUP_AZURE_MAX_AGE_DAYS", 365)?,
                max_bytes: u64::from(setting("EXCHEQUER_BACKUP_AZURE_MAX_SIZE_GB", 10)?)
                    * 1_000_000_000,
            })
        };
        let azure = || -> Result<Azure, String> {
            if plain.is_some() {
                return Err(format!("{} is set; use {}", names[0], names[1]));
            }
            limits()?;
            let link = link.ok_or_else(|| format!("{} isn't set", names[1]))?;
            let link = fs::read_to_string(&link)
                .map_err(|e| format!("can't read {} ({link}): {e}", names[1]))?;
            Ok(Azure {
                key: public_key(&key.ok_or_else(|| format!("{} isn't set", names[2]))?)?,
                container: Container::new(&link)?,
            })
        };
        let shown = limits().unwrap_or(Limits {
            max_age_days: 365,
            max_bytes: 10_000_000_000,
        });
        Some(Self::new(dir, azure(), shown))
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

    /// There's a new backup.
    pub fn ask(&self) {
        self.asked.notify_one();
    }

    /// Copies what's asked for; returns only if the settings are wrong.
    pub async fn run(self: Arc<Self>) {
        if self.azure.is_err() {
            return;
        }
        let mut retry = RETRY;
        loop {
            let this = self.clone();
            let now = OffsetDateTime::now_utc();
            let done = tokio::task::spawn_blocking(move || this.look(now))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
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
    fn look(&self, now: OffsetDateTime) -> Result<Next, String> {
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
        if copies
            .first()
            .is_none_or(|c| c.backup.at < newest.backup.at)
        {
            let name = format!("{}{ENCRYPTED}", newest.backup.file);
            let encrypted = Partial(self.dir.join(format!("{name}{PARTIAL}")));
            encrypt(
                &self.dir.join(&newest.backup.file),
                &encrypted.0,
                &*azure.key,
            )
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
        let mut blobs = azure.container.list()?;
        blobs.retain(|b| entry(&b.name, b.bytes, "").is_some());
        blobs.sort_by(|a, b| b.name.cmp(&a.name));
        self.update(|s| {
            s.copies = blobs
                .into_iter()
                .map(|Blob { name, bytes }| (name, bytes))
                .collect();
        });
        Ok(self.entries())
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

fn public_key(s: &str) -> Result<PublicKey, String> {
    let s = s.trim();
    if s.to_ascii_uppercase().starts_with("AGE-SECRET-KEY-") {
        return Err("EXCHEQUER_BACKUP_AZURE_PUBLIC_KEY is the private key; use the one that starts with age1".to_owned());
    }
    #[expect(deprecated, reason = "what `age-keygen` makes unless told otherwise")]
    let classic = s.parse::<age::x25519::Recipient>();
    if let Ok(k) = classic {
        return Ok(Box::new(k));
    }
    match s.parse::<age::pq::Recipient>() {
        Ok(k) => Ok(Box::new(k)),
        Err(_) => {
            Err("EXCHEQUER_BACKUP_AZURE_PUBLIC_KEY isn't an age public key (age1…)".to_owned())
        }
    }
}

/// Writes `from`, encrypted, to `to`; only its owner can read either.
fn encrypt(from: &Path, to: &Path, key: &dyn age::Recipient) -> io::Result<()> {
    let out = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(to)?;
    let mut writer = age::Encryptor::with_recipients(iter::once(key))
        .map_err(io::Error::other)?
        .wrap_output(out)?;
    io::copy(&mut File::open(from)?, &mut writer)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests;
