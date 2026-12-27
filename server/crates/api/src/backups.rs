//! Backups (design §14.2). They follow changes, never a schedule: soon after
//! a settlement is closed or bank files are imported, and once other changes
//! have stopped for an hour; or someone asks for one. The backup manager makes, stores and expires
//! them. `/api/v1/backups` says whether they work.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use backup_client::{Backup, Client, Reason};
use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio::sync::{Notify, watch};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::prices::WaitParams;
use crate::problem::{Problem, Query};

/// How long after the last change its backup starts.
#[derive(Debug, Clone, Copy)]
pub struct Waits {
    /// After an import or a closed settlement: a set of files gets one backup.
    pub event: Duration,
    /// After any other change, and after a failed backup.
    pub change: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            event: Duration::from_secs(2 * 60),
            change: Duration::from_secs(60 * 60),
        }
    }
}

/// While a backup waits, how often the wall clock is looked at: it goes on
/// while the host sleeps, but a sleeping task's timer doesn't.
const LOOK: Duration = Duration::from_secs(30);
/// How often a backup is tried; after that, the next change asks again.
const TRIES: u32 = 3;
/// Changes without a backup for longer than this are a warning.
const OVERDUE: time::Duration = time::Duration::days(2);
/// A change is dated when its transaction began, but a dump holds only those
/// committed before it: changes this close before one count as missed.
const OVERLAP: time::Duration = time::Duration::minutes(1);

/// The backup manager, if there's one.
#[derive(Clone, Default)]
pub struct Backups(Option<Arc<Inner>>);

struct Inner {
    client: Client,
    waits: Waits,
    waiting: Mutex<Option<Waiting>>,
    /// Told when what's waiting changes.
    asked: Notify,
    /// How many backups are being made, or wait for the manager.
    running: watch::Sender<usize>,
}

/// A backup being made, until dropped.
struct Running(Arc<Inner>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.send_modify(|n| *n -= 1);
    }
}

/// A backup that will start.
#[derive(Clone, Copy)]
struct Waiting {
    reason: Reason,
    due: OffsetDateTime,
    /// Tries that failed already.
    failed: u32,
}

impl Backups {
    #[must_use]
    pub fn new(client: Client, waits: Waits) -> Self {
        Self(Some(Arc::new(Inner {
            client,
            waits,
            waiting: Mutex::new(None),
            asked: Notify::new(),
            running: watch::Sender::new(0),
        })))
    }

    /// Something happened that wants a backup: it starts once nothing more
    /// has for a while.
    pub(crate) fn ask(&self, reason: Reason) {
        if let Some(inner) = &self.0 {
            inner.wait(reason, 0);
        }
    }

    /// Starts the backups asked for; never returns. Changes from before the
    /// server started may still need one. Without a manager, does nothing.
    pub async fn run(self, pool: PgPool) {
        let Some(inner) = self.0 else { return };
        inner.wait(Reason::Changes, 0);
        loop {
            let w = inner.next().await;
            let made = async {
                if !inner.unsaved(&pool).await? {
                    return Ok(None);
                }
                inner.running.send_modify(|n| *n += 1);
                let running = Running(inner.clone());
                running.make(w.reason).await.map(Some)
            };
            match made.await {
                Ok(_) => {}
                Err(error) => {
                    let failed = w.failed + 1;
                    tracing::error!(error, reason = ?w.reason, failed, "backup failed");
                    if failed < TRIES {
                        inner.wait(Reason::Changes, failed);
                    }
                }
            }
        }
    }
}

/// After each request that may have changed something, asks for a backup. If
/// nothing did change, none is made.
pub async fn follow(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let reads = req.method().is_safe();
    let res = next.run(req).await;
    // Even a refused one: a commit saves the rows it worked out again.
    if !reads {
        state.backups.ask(Reason::Changes);
    }
    res
}

impl Running {
    async fn make(self, reason: Reason) -> Result<Backup, String> {
        let b = self
            .0
            .client
            .backup(reason)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(file = b.file, bytes = b.bytes, ?reason, "backed up");
        Ok(b)
    }
}

impl Inner {
    /// Backs up in the background, unless a backup is already being made.
    fn start(self: &Arc<Self>) {
        let started = self.running.send_if_modified(|n| {
            let idle = *n == 0;
            *n += usize::from(idle);
            idle
        });
        if !started {
            return;
        }
        let running = Running(self.clone());
        tokio::spawn(async move {
            if let Err(error) = running.make(Reason::Manual).await {
                tracing::error!(error, reason = ?Reason::Manual, "backup failed");
            }
        });
    }

    fn wait(&self, reason: Reason, failed: u32) {
        let mut waiting = self.waiting.lock().expect("not poisoned");
        let wait = match reason {
            // An import's or a settlement's own backup covers these too; and
            // a retry doesn't put off what was asked for since.
            Reason::Changes
                if waiting.is_some_and(|w| w.reason != Reason::Changes || failed > 0) =>
            {
                return;
            }
            Reason::Changes => self.waits.change,
            _ => self.waits.event,
        };
        *waiting = Some(Waiting {
            reason,
            due: OffsetDateTime::now_utc() + wait,
            failed,
        });
        drop(waiting);
        self.asked.notify_one();
    }

    /// The next backup to make, once it's due. With none waiting, sleeps
    /// until one is asked for.
    async fn next(&self) -> Waiting {
        loop {
            let left = {
                let mut waiting = self.waiting.lock().expect("not poisoned");
                let now = OffsetDateTime::now_utc();
                if let Some(w) = waiting.take_if(|w| w.due <= now) {
                    return w;
                }
                waiting.map(|w| Duration::try_from(w.due - now).unwrap_or_default())
            };
            match left {
                // Or until something asks for one sooner.
                Some(left) => tokio::select! {
                    () = tokio::time::sleep(left.min(LOOK)) => {}
                    () = self.asked.notified() => {}
                },
                None => self.asked.notified().await,
            }
        }
    }

    /// Whether the newest backup misses a change, going by the audit log.
    async fn unsaved(&self, pool: &PgPool) -> Result<bool, String> {
        let status = self.client.status().await.map_err(|e| e.to_string())?;
        unsaved_since(pool, status.local.newest.map(|b| b.at))
            .await
            .map(|at| at.is_some())
            .map_err(|e| e.to_string())
    }
}

/// When the first change that isn't in the backup made at `newest` was made.
async fn unsaved_since(
    pool: &PgPool,
    newest: Option<OffsetDateTime>,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    store::audit::first_change(pool, newest.map(|at| at - OVERLAP)).await
}

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get, create))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupState {
    Ok,
    /// No backup manager is set up.
    Off,
    /// The backup manager doesn't answer.
    Unreachable,
    /// The backup before an upgrade failed, so the upgrade didn't run.
    UpgradeBlocked,
    /// Something changed over 2 days ago and isn't backed up.
    Overdue,
    /// The old `exchequer-backup` container still runs too, and deletes the
    /// manager's backups.
    OldContainer,
    /// The newest backup alone is over the size limit.
    OverLimit,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LastBackup {
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    bytes: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BackupFailure {
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    error: String,
}

/// What's stored on the local drive, and its limits.
#[derive(Debug, Serialize, ToSchema)]
pub struct StoredBackups {
    count: u64,
    bytes: u64,
    max_age_days: u32,
    max_bytes: u64,
}

/// A backup that can be restored.
#[derive(Debug, Serialize, ToSchema)]
pub struct AvailableBackup {
    /// Its file's name.
    file: String,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    bytes: u64,
    /// The version that last ran on the database it holds; `None` if it's not
    /// known.
    release: Option<String>,
    /// `local`, or the cloud storage it's in.
    location: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BackupStatus {
    /// Anything but `ok` needs attention.
    state: BackupState,
    /// A backup is being made: `GET /backups?wait=…` waits for it.
    running: bool,
    /// The newest good backup.
    last_backup: Option<LastBackup>,
    /// The last failure, which later backups may have made up for.
    last_failure: Option<BackupFailure>,
    /// When the first change that isn't backed up yet was made. Sign-ins
    /// don't count.
    #[serde(with = "time::serde::rfc3339::option")]
    unsaved_since: Option<OffsetDateTime>,
    /// `None` if the backup manager doesn't answer or isn't set up.
    stored: Option<StoredBackups>,
    /// Every stored backup, newest first.
    backups: Vec<AvailableBackup>,
}

/// Whether backups work: the newest one, the last failure, and what's stored;
/// once no backup is being made or the wait is over.
#[utoipa::path(get, path = "/backups", tag = "backups", security(("bearer" = [])),
    params(WaitParams),
    responses((status = OK, body = BackupStatus)))]
async fn get(
    State(state): State<AppState>,
    Query(p): Query<WaitParams>,
) -> Result<axum::Json<BackupStatus>, Problem> {
    if let Some(inner) = &state.backups.0 {
        let mut running = inner.running.subscribe();
        let _ = tokio::time::timeout(p.duration(), running.wait_for(|n| *n == 0)).await;
    }
    status(&state).await.map(axum::Json)
}

/// Back up now. It answers at once; `GET /backups` waits for it and tells how
/// it went. While a backup is being made, another isn't started; nor if the
/// last one is still up to date.
#[utoipa::path(post, path = "/backups", tag = "backups", security(("bearer" = [])),
    responses((status = ACCEPTED, body = BackupStatus),
              (status = OK, description = "The last backup is up to date: none was started", body = BackupStatus),
              (status = SERVICE_UNAVAILABLE, description = "No backup manager is set up, or it doesn't answer", body = Problem, content_type = "application/problem+json")))]
async fn create(
    State(state): State<AppState>,
) -> Result<(StatusCode, axum::Json<BackupStatus>), Problem> {
    let unavailable = |detail: String| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "backups-unavailable",
            "Can't back up",
        )
        .detail(detail)
    };
    let inner = state
        .backups
        .0
        .as_ref()
        .ok_or_else(|| unavailable("no backup manager is set up".to_owned()))?;
    inner
        .client
        .healthy()
        .await
        .map_err(|e| unavailable(e.to_string()))?;
    let before = status(&state).await?;
    if !before.running && before.last_backup.is_some() && before.unsaved_since.is_none() {
        return Ok((StatusCode::OK, axum::Json(before)));
    }
    inner.start();
    Ok((StatusCode::ACCEPTED, axum::Json(status(&state).await?)))
}

async fn status(state: &AppState) -> Result<BackupStatus, Problem> {
    let nothing = |state, running, last_failure| BackupStatus {
        state,
        running,
        last_backup: None,
        last_failure,
        unsaved_since: None,
        stored: None,
        backups: Vec::new(),
    };
    let Some(inner) = &state.backups.0 else {
        return Ok(nothing(BackupState::Off, false, None));
    };
    // Read first: a backup that ends meanwhile is then in what's stored.
    let running = *inner.running.borrow() > 0;
    let now = OffsetDateTime::now_utc();
    let (local, backups) = match inner.client.status().await {
        Ok(s) => (s.local, s.backups),
        Err(e) => {
            let failure = BackupFailure {
                at: now,
                error: e.to_string(),
            };
            return Ok(nothing(BackupState::Unreachable, running, Some(failure)));
        }
    };
    let newest = local.newest.as_ref();
    let unsaved_since = unsaved_since(&state.pool, newest.map(|b| b.at)).await?;
    let blocked = local
        .last_failure
        .as_ref()
        .is_some_and(|f| f.reason == Reason::Migration && newest.is_none_or(|b| b.at < f.at));
    let state = if blocked {
        BackupState::UpgradeBlocked
    } else if unsaved_since.is_some_and(|at| now - at > OVERDUE) {
        BackupState::Overdue
    } else if local.old_container {
        BackupState::OldContainer
    } else if local.bytes > local.max_bytes {
        BackupState::OverLimit
    } else {
        BackupState::Ok
    };
    Ok(BackupStatus {
        state,
        running,
        last_backup: local.newest.map(|b| LastBackup {
            at: b.at,
            bytes: b.bytes,
        }),
        last_failure: local.last_failure.map(|f| BackupFailure {
            at: f.at,
            error: f.error,
        }),
        unsaved_since,
        stored: Some(StoredBackups {
            count: local.count,
            bytes: local.bytes,
            max_age_days: local.max_age_days,
            max_bytes: local.max_bytes,
        }),
        backups: backups
            .into_iter()
            .map(|b| AvailableBackup {
                file: b.file,
                at: b.at,
                bytes: b.bytes,
                release: b.release,
                location: b.location,
            })
            .collect(),
    })
}
