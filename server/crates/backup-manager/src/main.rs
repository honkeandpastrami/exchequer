//! `exchequer-backup-manager`: makes a backup when asked, stores it, copies it
//! to Azure if that's set up, and deletes old ones. It has no schedule: the
//! server decides when. It's reachable only on the containers' private
//! network, and nothing it answers can delete a backup.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use backup_client::{Backup, Client, DUMP_TIMEOUT, Failed, Reason, Request, Status, Stored};
use clap::{Parser, Subcommand};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

use copies::Copies;
use dump::Postgres;
use local::Local;
use retention::Limits;

mod azure;
mod copies;
mod dump;
mod local;
mod openings;
mod restore;
mod retention;

const PORT: u16 = 7439;
/// The last failure, kept next to the backups so a restart remembers it.
const FAILURE_FILE: &str = ".last-failure.json";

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
    Backup,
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
    /// List the backups in Azure, newest first.
    ListAzure,
    /// Write a backup in Azure to the standard output, once it's been opened
    /// with a passkey on the web app's page.
    FetchAzure {
        file: String,
        /// The web app's address.
        site: String,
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
        Command::Backup => match here().backup(Reason::Manual).await {
            Ok(b) => {
                println!("wrote {}", b.file);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        },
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
        Command::ListAzure => copies::print_all(),
        Command::FetchAzure { file, site } => copies::fetch(&here(), &file, &site).await,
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
    /// `None` if Azure isn't set up.
    copies: Option<Arc<Copies>>,
    openings: openings::Openings,
    failure_file: PathBuf,
    last_failure: std::sync::Mutex<Option<Failed>>,
    /// Held while dumping: one at a time.
    dumping: Mutex<()>,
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
    let last_failure = std::fs::read(&failure_file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let manager = Arc::new(Manager {
        postgres: Postgres {
            passfile: dump::passfile()?,
        },
        copies: Copies::from_env(&dir).map(Arc::new),
        openings: openings::Openings::default(),
        local: Local::new(dir, limits, OffsetDateTime::now_utc()),
        failure_file,
        last_failure: std::sync::Mutex::new(last_failure),
        dumping: Mutex::new(()),
    });
    if let Err(e) = manager.local.tidy() {
        tracing::error!(error = %e, "can't tidy the backup directory");
    }
    if let Some(c) = &manager.copies {
        tokio::spawn(c.clone().run(manager.postgres.clone()));
    }
    let app = Router::new()
        .route("/backups", post(backup))
        .route("/status", get(status))
        .route("/copies", post(copy))
        .route("/openings", post(openings::start))
        .route("/openings/wait", post(openings::wait))
        .route("/openings/answer", post(openings::answer))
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
    let done = tokio::spawn(async move { m.backup(r.reason, r.since).await }).await;
    match done {
        Ok(Ok(b)) => Json(b).into_response(),
        Ok(Err(f)) => (StatusCode::INTERNAL_SERVER_ERROR, Json(f)).into_response(),
        Err(e) => {
            let f = Failed {
                at: OffsetDateTime::now_utc(),
                reason: r.reason,
                error: e.to_string(),
            };
            (StatusCode::INTERNAL_SERVER_ERROR, Json(f)).into_response()
        }
    }
}

/// There's a new passkey to encrypt copies to.
async fn copy(State(m): State<Arc<Manager>>) -> Json<bool> {
    if let Some(c) = &m.copies {
        c.ask();
    }
    Json(true)
}

async fn status(State(m): State<Arc<Manager>>) -> Response {
    let limits = m.local.limits();
    match m.local.list() {
        Ok(all) => {
            let local = Stored {
                count: all.len() as u64,
                bytes: all.iter().map(|b| b.bytes).sum(),
                newest: all.first().cloned(),
                last_failure: m.last_failure.lock().expect("not poisoned").clone(),
                max_age_days: limits.max_age_days,
                max_bytes: limits.max_bytes,
                old_container: m.local.others(&all),
            };
            let copies = m.copies.as_ref().map(|c| c.status(&all));
            let mut backups = all;
            if let Some(c) = &m.copies {
                backups.extend(c.list());
                backups.sort_by_key(|b| std::cmp::Reverse(b.at));
            }
            Json(Status {
                local,
                copies,
                backups,
            })
            .into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "can't read the backup directory");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

impl Manager {
    async fn backup(
        &self,
        reason: Reason,
        since: Option<OffsetDateTime>,
    ) -> Result<Backup, Failed> {
        // Whoever asked for the one being written may have restarted, and be
        // asking again: it's looked for once that's done.
        let _one = self.dumping.lock().await;
        if let Some(since) = since
            && let Some(b) = self.made_for_migration(since).await
        {
            tracing::info!(file = b.file, "already backed up");
            return Ok(b);
        }
        let made = tokio::time::timeout(DUMP_TIMEOUT, self.dump(reason))
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "it took over {} minutes",
                    DUMP_TIMEOUT.as_secs() / 60
                ))
            });
        match made {
            Ok(b) => {
                tracing::info!(file = b.file, bytes = b.bytes, ?reason, "backed up");
                if let Err(e) = self.local.expire(OffsetDateTime::now_utc()) {
                    tracing::error!(error = %e, "can't delete old backups");
                }
                // In the background: whoever asked waits for the local one only.
                if let Some(c) = &self.copies {
                    c.ask();
                }
                Ok(b)
            }
            Err(error) => {
                tracing::error!(error, ?reason, "backup failed");
                let failed = Failed {
                    at: OffsetDateTime::now_utc(),
                    reason,
                    error,
                };
                // On a full drive this fails too; it's still in memory.
                if let Ok(json) = serde_json::to_vec(&failed)
                    && let Err(e) = std::fs::write(&self.failure_file, json)
                {
                    tracing::warn!(error = %e, "can't record the failure");
                }
                *self.last_failure.lock().expect("not poisoned") = Some(failed.clone());
                Err(failed)
            }
        }
    }

    /// The newest backup, if it was made for a migration since `since` and the
    /// database still has its schema.
    async fn made_for_migration(&self, since: OffsetDateTime) -> Option<Backup> {
        let newest = self.local.entries().ok()?.into_iter().next()?;
        // Names are by the second.
        (newest.before_migration
            && newest.backup.at.unix_timestamp() >= since.unix_timestamp()
            && self.postgres.schema().await.ok()? == newest.backup.schema)
            .then_some(newest.backup)
    }

    async fn dump(&self, reason: Reason) -> Result<Backup, String> {
        // Names are by the second, and this backup must be the newest.
        let newest = self.local.list().map_err(|e| e.to_string())?;
        if let Some(b) = newest.first()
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
        self.local
            .keep(&partial.0)
            .map_err(|e| format!("can't store the backup: {e}"))
    }
}

/// A file being written: deleted unless it became a backup.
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
