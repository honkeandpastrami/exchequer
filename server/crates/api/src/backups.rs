//! Backups (design §14.2). The server decides when: soon after a settlement
//! is closed or bank files are imported, and when something changed and the
//! last backup is over a day old. The backup manager makes, stores and
//! expires them. `/api/v1/backups` says whether they work.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use backup_client::{Client, Reason};
use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio::time::Instant;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::problem::Problem;

/// After an import or a closed settlement, the backup waits until there's
/// been none for this long: a set of files gets one backup.
const QUIET: Duration = Duration::from_secs(2 * 60);
/// How often the server looks at the clock. A sleeping host doesn't tick, so
/// this is how soon after waking an overdue check runs.
const TICK: Duration = Duration::from_secs(30);
/// How often it checks whether a backup is due, and tries a failed one again.
const CHECK: time::Duration = time::Duration::hours(1);
/// Changes wait at most this long for a backup.
const DUE: time::Duration = time::Duration::days(1);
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
    quiet: Duration,
    tick: Duration,
    /// The last event that wants a backup, and when.
    asked: Mutex<Option<(Reason, Instant)>>,
}

impl Backups {
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self::paced(client, QUIET, TICK)
    }

    /// With other waits than [`QUIET`] and [`TICK`], for tests.
    #[must_use]
    pub fn paced(client: Client, quiet: Duration, tick: Duration) -> Self {
        Self(Some(Arc::new(Inner {
            client,
            quiet,
            tick,
            asked: Mutex::new(None),
        })))
    }

    /// Asks for a backup soon, in the background.
    pub(crate) fn ask(&self, reason: Reason) {
        if let Some(inner) = &self.0 {
            *inner.asked.lock().expect("not poisoned") = Some((reason, Instant::now()));
        }
    }

    /// Asks the manager for backups when they're due; never returns. Without
    /// a manager, does nothing.
    pub async fn run(self, pool: PgPool) {
        let Some(inner) = self.0 else { return };
        let mut checked: Option<OffsetDateTime> = None;
        let mut failed = false;
        loop {
            let now = OffsetDateTime::now_utc();
            let mut reason = inner.quiet();
            // By the wall clock, which goes on while the host sleeps; a clock
            // set back counts as due.
            let check = checked.is_none_or(|c| now - c >= CHECK || now < c);
            if reason.is_none() && check {
                checked = Some(now);
                reason = if failed {
                    Some(Reason::Changes)
                } else {
                    inner.due(&pool, now).await
                };
            }
            if let Some(reason) = reason {
                checked = Some(now);
                match inner.client.backup(reason).await {
                    Ok(b) => {
                        tracing::info!(file = b.file, bytes = b.bytes, ?reason, "backed up");
                        failed = false;
                    }
                    Err(e) => {
                        tracing::error!(error = %e, ?reason, "backup failed; trying again in an hour");
                        failed = true;
                    }
                }
            }
            tokio::time::sleep(inner.tick).await;
        }
    }
}

impl Inner {
    /// Takes the backup asked for, once it's been quiet.
    fn quiet(&self) -> Option<Reason> {
        self.asked
            .lock()
            .expect("not poisoned")
            .take_if(|(_, at)| at.elapsed() >= self.quiet)
            .map(|(reason, _)| reason)
    }

    /// Whether something changed since the last backup, over a day ago.
    async fn due(&self, pool: &PgPool, now: OffsetDateTime) -> Option<Reason> {
        let newest = match self.client.status().await {
            Ok(s) => s.local.newest.map(|b| b.at),
            Err(e) => {
                tracing::error!(error = %e, "can't check the backups");
                return None;
            }
        };
        if newest.is_some_and(|at| now - at < DUE) {
            return None;
        }
        match unsaved_since(pool, newest).await {
            Ok(changed) => changed.map(|_| Reason::Changes),
            Err(e) => {
                tracing::error!(error = %e, "can't check for changes to back up");
                None
            }
        }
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
    OpenApiRouter::new().routes(routes!(get))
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

#[derive(Debug, Serialize, ToSchema)]
pub struct BackupStatus {
    /// Anything but `ok` and `off` needs attention.
    state: BackupState,
    /// The newest good backup.
    last_backup: Option<LastBackup>,
    /// The last failure, which later backups may have made up for.
    last_failure: Option<BackupFailure>,
    /// When the first change that isn't backed up yet was made.
    #[serde(with = "time::serde::rfc3339::option")]
    unsaved_since: Option<OffsetDateTime>,
    /// `None` if the backup manager doesn't answer or isn't set up.
    stored: Option<StoredBackups>,
}

/// Whether backups work: the newest one, the last failure, and what's stored.
#[utoipa::path(get, path = "/backups", tag = "backups", security(("bearer" = [])),
    responses((status = OK, body = BackupStatus)))]
async fn get(State(state): State<AppState>) -> Result<axum::Json<BackupStatus>, Problem> {
    let nothing = |state, last_failure| {
        axum::Json(BackupStatus {
            state,
            last_backup: None,
            last_failure,
            unsaved_since: None,
            stored: None,
        })
    };
    let Some(inner) = &state.backups.0 else {
        return Ok(nothing(BackupState::Off, None));
    };
    let now = OffsetDateTime::now_utc();
    let local = match inner.client.status().await {
        Ok(s) => s.local,
        Err(e) => {
            let failure = BackupFailure {
                at: now,
                error: e.to_string(),
            };
            return Ok(nothing(BackupState::Unreachable, Some(failure)));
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
    } else if local.bytes > local.max_bytes {
        BackupState::OverLimit
    } else {
        BackupState::Ok
    };
    Ok(axum::Json(BackupStatus {
        state,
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
    }))
}
