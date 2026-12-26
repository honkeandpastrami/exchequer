//! `exchequer-backup-manager` (design §14.2): makes a backup when asked,
//! stores it, and deletes old ones. It has no schedule: the server decides
//! when. It's reachable only on the containers' private network, and nothing
//! it answers can delete a backup.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use backup_client::{Client, DUMP_TIMEOUT, Done, Failed, Reason, Request, Status, Stored};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

use dump::Postgres;
use local::Local;
use retention::Limits;

mod data;
mod dump;
mod local;
mod restore;
mod retention;

const PORT: u16 = 7439;
/// The last failure, kept next to the backups so a restart remembers it.
const FAILURE_FILE: &str = ".last-failure.json";
/// When the newest backup was last found up to date, likewise.
const UNCHANGED_FILE: &str = ".unchanged.json";

#[derive(Parser)]
#[command(about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Wait for requests (the default).
    Serve,
    /// Ask the running manager for a backup, and wait for it:
    /// `podman exec exchequer-backup-manager exchequer-backup-manager backup`.
    Backup {
        /// Keep it even if nothing changed since the newest one.
        #[arg(long)]
        always: bool,
    },
    /// Restore a backup into the database `PGDATABASE` names, which must be
    /// empty. Needs no running manager. `deploy/restore` does it all.
    Restore {
        /// Drop and recreate the database first, once the file is checked.
        #[arg(long)]
        replace: bool,
        file: PathBuf,
        /// What `exchequer-server schema-version` prints: a newer dump is refused.
        server_schema: Option<i64>,
        /// What `exchequer-server release` prints, for the messages.
        server_release: Option<String>,
    },
    /// Exit 0 if the running manager answers; the container's health check.
    Healthcheck,
}

#[tokio::main]
async fn main() -> ExitCode {
    let here = || Client::new(&format!("http://127.0.0.1:{}", port()));
    let done = match Cli::parse().command.unwrap_or(Command::Serve) {
        Command::Serve => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
                )
                .with_ansi(false)
                .init();
            serve().await
        }
        Command::Backup { always } => {
            let done = if always {
                here().backup_always(Reason::Manual).await
            } else {
                here().backup(Reason::Manual).await
            };
            done.map_err(|e| e.to_string()).map(|d| {
                if d.skipped {
                    println!("nothing changed since {}", d.backup.file);
                } else {
                    println!("wrote {}", d.backup.file);
                }
            })
        }
        Command::Restore {
            replace,
            file,
            server_schema,
            server_release,
        } => {
            let server = server_schema.map(|schema| restore::Server {
                schema,
                release: server_release,
            });
            restore(&file, server, replace).await
        }
        Command::Healthcheck => here().healthy().await.map_err(|e| e.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("exchequer-backup-manager: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn restore(
    file: &Path,
    server: Option<restore::Server>,
    replace: bool,
) -> Result<(), String> {
    let postgres = Postgres {
        passfile: dump::passfile()?,
    };
    let done = restore::restore(&postgres, file, server, replace).await;
    if let Some(p) = &postgres.passfile {
        let _ = std::fs::remove_file(p);
    }
    done
}

fn port() -> u16 {
    std::env::var("EXCHEQUER_BACKUP_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(PORT)
}

struct Manager {
    postgres: Postgres,
    local: Local,
    failure_file: PathBuf,
    last_failure: std::sync::Mutex<Option<Failed>>,
    unchanged_file: PathBuf,
    unchanged: std::sync::Mutex<Option<Unchanged>>,
    /// Held while dumping: one at a time.
    dumping: Mutex<()>,
}

/// The database held the same data as this backup, then.
#[derive(Clone, Serialize, Deserialize)]
struct Unchanged {
    file: String,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
}

async fn serve() -> Result<(), String> {
    let dir = PathBuf::from(
        std::env::var_os("EXCHEQUER_BACKUP_DIR").unwrap_or_else(|| "/backups".into()),
    );
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    let limits = Limits {
        max_age_days: setting("EXCHEQUER_BACKUP_MAX_AGE_DAYS", 365)?,
        max_bytes: u64::from(setting("EXCHEQUER_BACKUP_MAX_SIZE_GB", 10)?) * 1_000_000_000,
    };
    let failure_file = dir.join(FAILURE_FILE);
    let last_failure = recall(&failure_file);
    let unchanged_file = dir.join(UNCHANGED_FILE);
    let unchanged = recall(&unchanged_file);
    let manager = Arc::new(Manager {
        postgres: Postgres {
            passfile: dump::passfile()?,
        },
        local: Local::new(dir, limits, OffsetDateTime::now_utc()),
        failure_file,
        last_failure: std::sync::Mutex::new(last_failure),
        unchanged_file,
        unchanged: std::sync::Mutex::new(unchanged),
        dumping: Mutex::new(()),
    });
    if let Err(e) = manager.local.tidy() {
        tracing::error!(error = %e, "can't tidy the backup directory");
    }
    let app = Router::new()
        .route("/backups", post(backup))
        .route("/status", get(status))
        .route("/healthz", get(async || Json(true)))
        .with_state(manager);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port()))
        .await
        .map_err(|e| format!("can't listen: {e}"))?;
    tracing::info!(
        port = port(),
        max_age_days = limits.max_age_days,
        max_bytes = limits.max_bytes,
        "ready"
    );
    // Stopping doesn't wait for a dump: its unfinished file isn't a backup.
    tokio::select! {
        r = axum::serve(listener, app) => r.map_err(|e| e.to_string()),
        () = stopped() => Ok(()),
    }
}

/// What [`note`] wrote; `None` if it's missing or damaged.
fn recall<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Writes it for the next start. On a full drive this fails; it's still in
/// memory.
fn note(file: &Path, what: &impl Serialize) {
    if let Ok(json) = serde_json::to_vec(what)
        && let Err(e) = std::fs::write(file, json)
    {
        tracing::warn!(error = %e, file = %file.display(), "can't write");
    }
}

/// A whole number, at least 1.
fn setting(name: &str, default: u32) -> Result<u32, String> {
    match std::env::var(name) {
        Ok(v) => match v.parse() {
            Ok(n) if n >= 1 => Ok(n),
            _ => Err(format!("{name} must be a whole number, at least 1: {v:?}")),
        },
        Err(_) => Ok(default),
    }
}

async fn backup(State(m): State<Arc<Manager>>, Json(r): Json<Request>) -> Response {
    // On its own task: it finishes even if whoever asked stops waiting.
    let reason = r.reason;
    let done = tokio::spawn(async move { m.backup(&r).await }).await;
    match done {
        Ok(Ok(d)) => Json(d).into_response(),
        Ok(Err(f)) => (StatusCode::INTERNAL_SERVER_ERROR, Json(f)).into_response(),
        Err(e) => {
            let f = Failed {
                at: OffsetDateTime::now_utc(),
                reason,
                error: e.to_string(),
            };
            (StatusCode::INTERNAL_SERVER_ERROR, Json(f)).into_response()
        }
    }
}

async fn status(State(m): State<Arc<Manager>>) -> Response {
    let limits = m.local.limits();
    match m.local.list() {
        Ok(all) => Json(Status {
            local: Stored {
                count: all.len() as u64,
                bytes: all.iter().map(|b| b.bytes).sum(),
                newest: all.first().cloned(),
                unchanged_at: m
                    .unchanged
                    .lock()
                    .expect("not poisoned")
                    .as_ref()
                    .filter(|u| all.first().is_some_and(|b| b.file == u.file))
                    .map(|u| u.at),
                last_failure: m.last_failure.lock().expect("not poisoned").clone(),
                max_age_days: limits.max_age_days,
                max_bytes: limits.max_bytes,
                old_container: m.local.others(&all),
            },
            backups: all,
        })
        .into_response(),
        Err(e) => {
            tracing::error!(error = %e, "can't read the backup directory");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

impl Manager {
    async fn backup(&self, r: &Request) -> Result<Done, Failed> {
        let reason = r.reason;
        // Servers don't ask for it by name.
        let always = r.always || reason == Reason::Migration;
        let _one = self.dumping.lock().await;
        let made = tokio::time::timeout(DUMP_TIMEOUT, self.dump(reason, always))
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "it took over {} minutes",
                    DUMP_TIMEOUT.as_secs() / 60
                ))
            });
        match made {
            Ok(d) => {
                if d.skipped {
                    tracing::info!(newest = d.backup.file, ?reason, "nothing changed");
                } else {
                    tracing::info!(
                        file = d.backup.file,
                        bytes = d.backup.bytes,
                        ?reason,
                        "backed up"
                    );
                }
                if let Err(e) = self.local.expire(OffsetDateTime::now_utc()) {
                    tracing::error!(error = %e, "can't delete old backups");
                }
                Ok(d)
            }
            Err(error) => {
                tracing::error!(error, ?reason, "backup failed");
                let failed = Failed {
                    at: OffsetDateTime::now_utc(),
                    reason,
                    error,
                };
                note(&self.failure_file, &failed);
                *self.last_failure.lock().expect("not poisoned") = Some(failed.clone());
                Err(failed)
            }
        }
    }

    /// Dumps the database. Unless `always`, the dump is dropped if the newest
    /// backup holds the same data.
    async fn dump(&self, reason: Reason, always: bool) -> Result<Done, String> {
        // Names are by the second, and this backup must be the newest.
        let newest = self.local.list().map_err(|e| e.to_string())?;
        let newest = newest.into_iter().next();
        if let Some(b) = &newest
            && b.at.unix_timestamp() == OffsetDateTime::now_utc().unix_timestamp()
        {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let schema = self.postgres.schema().await?;
        let release = self.postgres.release().await?;
        let at = OffsetDateTime::now_utc();
        let partial = Partial(
            self.local
                .start(at, schema, release.as_deref(), reason)
                .map_err(|e| format!("can't write to the backup directory: {e}"))?,
        );
        self.postgres.dump(&partial.0).await?;
        if !always
            && let Some(newest) = newest.filter(|b| b.schema == schema)
            && self.same(&partial.0, &self.local.path(&newest)).await?
        {
            let unchanged = Unchanged {
                file: newest.file.clone(),
                at,
            };
            note(&self.unchanged_file, &unchanged);
            *self.unchanged.lock().expect("not poisoned") = Some(unchanged);
            return Ok(Done {
                backup: newest,
                skipped: true,
            });
        }
        self.local
            .keep(&partial.0)
            .map(|backup| Done {
                backup,
                skipped: false,
            })
            .map_err(|e| format!("can't store the backup: {e}"))
    }

    /// Whether a new dump and the newest backup hold the same data. Not if
    /// that backup can't be read: then the new one is needed.
    async fn same(&self, new: &Path, newest: &Path) -> Result<bool, String> {
        let new = self.postgres.data(new).await?;
        match self.postgres.data(newest).await {
            Ok(old) => Ok(old == new),
            Err(error) => {
                tracing::warn!(error, file = %newest.display(), "can't read the newest backup");
                Ok(false)
            }
        }
    }
}

/// A dump being written: deleted unless it became a backup.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Resolves when the container is stopped: SIGTERM, or SIGINT, which the
/// postgres image asks for.
async fn stopped() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("can install a SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
