//! The backup manager's messages, and the client the server asks it with. The
//! manager only does what it's asked; when to back up is the server's decision.

use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub mod keys;
pub mod versions;

/// The longest a dump may take: the manager stops it then.
pub const DUMP_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How long a manager that doesn't answer is tried again: an update restarts
/// it along with the server.
const RESTARTING: Duration = Duration::from_secs(2 * 60);

/// Why a backup is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A settlement was closed.
    Settlement,
    /// Bank files were imported.
    Import,
    /// The ledger changed since the last backup.
    Changes,
    /// Migrations are about to run. These backups are kept longer.
    Migration,
    /// Someone asked (Setup → Backups; `exchequer-backup-manager backup`;
    /// `deploy/restore`).
    Manual,
}

/// `POST /backups`: back up now. Answered once that's done ([`Backup`]) or
/// has failed ([`Failed`]).
#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub reason: Reason,
    /// Before a migration: a backup made for one since then will do, if it's
    /// the newest and has the database's schema.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub since: Option<OffsetDateTime>,
}

/// A stored backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    /// Its file's name.
    pub file: String,
    /// When its dump started: it holds what was saved before then.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub bytes: u64,
    /// The newest migration in it.
    pub schema: i64,
    /// The release that last ran on the database; `None` in older ones.
    #[serde(default)]
    pub release: Option<String>,
    /// Where it is: [`LOCAL`]; for a cloud copy, its vendor and container.
    pub location: String,
}

/// The local drive.
pub const LOCAL: &str = "local";

/// A backup that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failed {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub reason: Reason,
    pub error: String,
}

/// One place backups are stored, and its limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stored {
    pub newest: Option<Backup>,
    pub last_failure: Option<Failed>,
    pub count: u64,
    pub bytes: u64,
    pub max_age_days: u32,
    pub max_bytes: u64,
    /// The old `exchequer-backup` container still runs on this directory,
    /// where it deletes all but the newest 30.
    #[serde(default)]
    pub old_container: bool,
}

/// The copies in the cloud, encrypted, and their limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Copies {
    pub location: String,
    pub newest: Option<Backup>,
    pub count: u64,
    pub bytes: u64,
    pub max_age_days: u32,
    pub max_bytes: u64,
    /// Why the last try failed; `None` once one works.
    pub failure: Option<CopyFailed>,
    /// When the oldest local backup newer than every copy was made.
    #[serde(with = "time::serde::rfc3339::option")]
    pub waiting_since: Option<OffsetDateTime>,
    /// Blob versioning is on: Azure keeps what the manager deletes.
    pub keeps_deleted: bool,
    /// When the link to the cloud storage stops working, if that's known.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub link_expires: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyFailed {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub error: String,
}

/// `GET /status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    /// The local drive.
    pub local: Stored,
    /// `None` if no cloud storage is set up.
    #[serde(default)]
    pub copies: Option<Copies>,
    /// Every stored backup, newest first.
    pub backups: Vec<Backup>,
}

/// Someone at a terminal wants to open a copy, and waits for a passkey's secret
/// from the page they were sent to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Opening {
    /// Part of the page's link: whoever has it may answer.
    pub code: String,
    /// `None` until the page answers.
    #[serde(default)]
    pub secret: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the backup failed: {}", .0.error)]
    Failed(Failed),
    #[error("the backup manager doesn't answer: {0}")]
    Unreachable(String),
}

#[derive(Debug, Clone)]
pub struct Client {
    url: String,
    agent: ureq::Agent,
}

impl Client {
    /// `url` is where the manager listens, e.g.
    /// `http://exchequer-backup-manager:7439`.
    #[must_use]
    pub fn new(url: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .build()
            .into();
        Self {
            url: url.trim_end_matches('/').to_owned(),
            agent,
        }
    }

    /// Backs up now, and waits until it's done or has failed. A manager that
    /// doesn't answer is tried again for 2 minutes.
    pub async fn backup(&self, reason: Reason) -> Result<Backup, Error> {
        self.ask(reason, None).await
    }

    /// The backup to make before a migration: one made for it since `since`,
    /// waiting for it if it's still being written, or else a new one.
    pub async fn backup_for_migration(&self, since: OffsetDateTime) -> Result<Backup, Error> {
        self.ask(Reason::Migration, Some(since)).await
    }

    async fn ask(&self, reason: Reason, since: Option<OffsetDateTime>) -> Result<Backup, Error> {
        let mut silent_since = None;
        loop {
            let client = self.clone();
            let tried = blocking(move || client.post_backup(reason, since)).await;
            match tried {
                Err(Error::Unreachable(_))
                    if silent_since.get_or_insert_with(Instant::now).elapsed() < RESTARTING =>
                {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                done => return done,
            }
        }
    }

    /// Whether the manager answers. Doesn't touch the backup drive.
    pub async fn healthy(&self) -> Result<(), Error> {
        self.get("healthz").await.map(|_: bool| ())
    }

    pub async fn status(&self) -> Result<Status, Error> {
        self.get("status").await
    }

    /// There's a new key to encrypt copies to: copies the newest backup if it's
    /// waiting for one.
    pub async fn copy(&self) -> Result<(), Error> {
        self.post("copies", &()).await.map(|_: bool| ())
    }

    /// Starts an opening; an earlier one ends.
    pub async fn start_opening(&self) -> Result<Opening, Error> {
        self.post("openings", &()).await
    }

    /// The opening, once it has been answered or a while has passed; `None` if
    /// it's over.
    pub async fn opening(&self, code: &str) -> Result<Option<Opening>, Error> {
        let asked = Opening {
            code: code.to_owned(),
            secret: None,
        };
        self.post("openings/wait", &asked).await
    }

    /// Answers one; whether it was waiting for that.
    pub async fn answer(&self, opening: &Opening) -> Result<bool, Error> {
        self.post("openings/answer", opening).await
    }

    async fn post<T: DeserializeOwned + Send + 'static>(
        &self,
        path: &'static str,
        body: &impl Serialize,
    ) -> Result<T, Error> {
        let body = serde_json::to_vec(body).map_err(unreachable)?;
        let client = self.clone();
        blocking(move || {
            let r = client
                .agent
                .post(format!("{}/{path}", client.url))
                .config()
                .timeout_global(Some(Duration::from_secs(60)))
                .build()
                .content_type("application/json")
                .send(&body[..])
                .map_err(unreachable)?;
            read(r)
        })
        .await
    }

    async fn get<T: DeserializeOwned + Send + 'static>(
        &self,
        path: &'static str,
    ) -> Result<T, Error> {
        let client = self.clone();
        blocking(move || {
            let r = client
                .agent
                .get(format!("{}/{path}", client.url))
                .config()
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .call()
                .map_err(unreachable)?;
            read(r)
        })
        .await
    }

    fn post_backup(&self, reason: Reason, since: Option<OffsetDateTime>) -> Result<Backup, Error> {
        let body = serde_json::to_vec(&Request { reason, since }).map_err(unreachable)?;
        let r = self
            .agent
            .post(format!("{}/backups", self.url))
            .config()
            // Room for the dump's own limit to be reported.
            .timeout_global(Some(DUMP_TIMEOUT + Duration::from_secs(60)))
            .build()
            .content_type("application/json")
            .send(&body[..])
            .map_err(unreachable)?;
        if r.status().is_success() {
            read(r)
        } else {
            Err(Error::Failed(read(r)?))
        }
    }
}

fn unreachable(e: impl std::fmt::Display) -> Error {
    Error::Unreachable(e.to_string())
}

fn read<T: DeserializeOwned>(mut r: ureq::http::Response<ureq::Body>) -> Result<T, Error> {
    let body = r.body_mut().read_to_vec().map_err(unreachable)?;
    serde_json::from_slice(&body).map_err(unreachable)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(f).await.map_err(unreachable)?
}
