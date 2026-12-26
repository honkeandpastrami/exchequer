//! Upgrades the database when the server starts (design §14.3): a backup
//! first, then every pending migration, or nothing. A failure keeps the
//! server up, showing it ([`Gate`]).

use std::sync::Arc;

use backup_client::versions::Versions;
use backup_client::{Client, Reason};
use sqlx::migrate::{MigrateError, Migrator};
use sqlx::{Connection, PgConnection, PgPool};
use store::installation::{self, Installation, Tried};
use store::upgrade::{self, Plan};
use time::Duration;

use crate::gate::{Gate, Phase, Step, Why};

/// An update cut short (the machine went off, say) starts over by itself,
/// but not forever: it may be what brings the server down.
const CUT_SHORT: i32 = 3;

pub struct Upgrade {
    pub pool: PgPool,
    pub migrator: &'static Migrator,
    pub release: String,
    pub manager: Option<Client>,
    pub versions: Versions,
    pub gate: Gate,
}

/// How long to wait for the database to answer once.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(10);

/// The shortest and longest wait, in seconds, before trying the database again
/// after `failures` in a row. Both double: 1–2, 2–4… up to 30–300.
fn wait(failures: u32) -> (u64, u64) {
    let doubled = 1 << failures.min(16);
    (30.min(doubled), 300.min(2 * doubled))
}

enum Failure {
    /// The database doesn't answer, or stopped halfway.
    NoDatabase(String),
    /// This server can't use the database at all.
    TooOld(String),
    /// Known from an earlier start; nothing was tried now.
    Again(Why),
    Now(Why, String),
}

impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        // 08: connection; 28: password; 3D: no such database; 53: out of disk,
        // memory or connections; 57P: shut down.
        let gone = match &e {
            sqlx::Error::Database(d) => d.code().is_some_and(|c| {
                ["08", "28", "3D", "53", "57P"]
                    .iter()
                    .any(|p| c.starts_with(p))
            }),
            sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::Protocol(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::WorkerCrashed => true,
            _ => false,
        };
        if gone {
            Self::NoDatabase(e.to_string())
        } else {
            Self::Now(Why::Migration, e.to_string())
        }
    }
}

impl From<upgrade::Error> for Failure {
    fn from(e: upgrade::Error) -> Self {
        let error = e.to_string();
        match e {
            upgrade::Error::Newer(_) => Self::TooOld(error),
            upgrade::Error::Refused { .. } => Self::Now(Why::Check, error),
            upgrade::Error::Db(e)
            | upgrade::Error::Migrate(
                MigrateError::Execute(e) | MigrateError::ExecuteMigration(e, _),
            ) => match Self::from(e) {
                Self::NoDatabase(_) => Self::NoDatabase(error),
                _ => Self::Now(Why::Migration, error),
            },
            upgrade::Error::Migrate(_) => Self::Now(Why::Migration, error),
        }
    }
}

impl Upgrade {
    /// Returns once the database is ready for this release. If the upgrade
    /// fails, waits for someone to press *Try again*.
    pub async fn finish(self: Arc<Self>) {
        // In a task of its own: a panic is a failure like the others.
        while let Err(e) = tokio::spawn(self.clone().tries()).await {
            tracing::error!(error = %e, "the upgrade stopped");
            self.gate.show(Phase::Failed {
                why: Why::Bug,
                works_with: None,
            });
            self.gate.asked_again().await;
        }
    }

    async fn tries(self: Arc<Self>) {
        let (mut asked, mut unanswered) = (false, 0);
        while let Err(failure) = self.attempt(asked).await {
            if let Failure::NoDatabase(error) = failure {
                let (min, max) = wait(unanswered);
                let seconds = fastrand::u64(min..=max);
                tracing::error!(
                    error,
                    retry_seconds = seconds,
                    "the database doesn't answer"
                );
                self.gate.show(Phase::NoDatabase);
                tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                unanswered += 1;
                asked = false;
                continue;
            }
            self.show(failure).await;
            self.gate.asked_again().await;
            tracing::info!("trying the upgrade again");
            (asked, unanswered) = (true, 0);
        }
    }

    /// Runs what's pending, unless that failed before and would again.
    /// An empty database needs no backup; any other isn't touched without one.
    async fn attempt(&self, asked: bool) -> Result<(), Failure> {
        // Just once: the pool would keep trying on its own.
        let options = self.pool.connect_options();
        let answer = PgConnection::connect_with(&options);
        match tokio::time::timeout(ANSWER, answer).await {
            Ok(db) => db?.close().await?,
            Err(_) => return Err(Failure::NoDatabase("no answer".to_owned())),
        }
        let plan = upgrade::plan(&mut *self.pool.acquire().await?, self.migrator).await?;
        let known = installation::read(&self.pool).await?;
        if !plan.pending.is_empty() {
            if !asked && let Some(why) = self.fails_again(&known).await {
                return Err(Failure::Again(why));
            }
            self.upgrade(&plan, &known).await?;
        }
        // Outside a release's image the table is empty: this one, then.
        let schema = self.migrator.iter().map(|m| m.version).max();
        let needs = schema
            .and_then(|s| self.versions.of(s))
            .map_or(self.release.as_str(), |(first, _)| first);
        installation::runs(&self.pool, &self.release, needs).await?;
        Ok(())
    }

    async fn upgrade(&self, plan: &Plan, known: &Installation) -> Result<(), Failure> {
        let step = |step| {
            self.gate.show(Phase::Updating { step });
        };
        let backup = match plan.applied {
            None => None,
            Some(schema) => {
                step(Step::BackingUp);
                Some(self.back_up(schema, known.tried.as_ref()).await?)
            }
        };
        tracing::info!(pending = ?plan.pending, backup, "upgrading the database");
        step(Step::Updating);
        let backup = backup.as_deref();
        installation::trying(&self.pool, &self.release, backup).await?;
        let done = upgrade::run(&self.pool, self.migrator, &self.release, backup).await?;
        tracing::info!(migrations = done.pending.len(), "database upgraded");
        Ok(())
    }

    /// Why the last try failed, if this one would for the same reason: it's
    /// the same release, on the same data. A backup may work now.
    async fn fails_again(&self, known: &Installation) -> Option<Why> {
        let tried = known.tried.as_ref()?;
        if tried.release != self.release {
            return None;
        }
        let why = match &tried.failure {
            None => (tried.cut_short >= CUT_SHORT).then_some(Why::CutShort),
            Some(f) => Why::from_slug(f).filter(|w| matches!(w, Why::Check | Why::Migration)),
        }?;
        let changed = store::audit::first_change(&self.pool, Some(tried.at)).await;
        matches!(changed, Ok(None)).then_some(why)
    }

    /// The backup to go back to: a new one, or the one an earlier try of this
    /// release made, if nothing changed since. Otherwise trying over and over
    /// would fill the drive.
    async fn back_up(&self, schema: i64, tried: Option<&Tried>) -> Result<String, Failure> {
        let Some(manager) = &self.manager else {
            return Err(Failure::Now(
                Why::NoManager,
                "this release changes the database, and backs it up first: \
                 set up the backup manager and EXCHEQUER_BACKUP_MANAGER (deploy/README.md)"
                    .to_owned(),
            ));
        };
        if let Some(file) = tried
            .filter(|t| t.release == self.release)
            .and_then(|t| t.backup.as_ref())
            && let Ok(status) = manager.status().await
            && let Some(newest) = status.local.newest
            && newest.file == *file
            && newest.schema == schema
            // A change is dated when its transaction began.
            && store::audit::first_change(&self.pool, Some(newest.at - Duration::minutes(1)))
                .await?
                .is_none()
        {
            tracing::info!(file, "nothing changed since the last try: using its backup");
            return Ok(file.clone());
        }
        tracing::info!("backing up before the upgrade");
        match manager.backup(Reason::Migration).await {
            Ok(d) => Ok(d.backup.file),
            Err(e) => Err(Failure::Now(Why::Backup, e.to_string())),
        }
    }

    /// Logs and saves a failure, and shows it.
    async fn show(&self, failure: Failure) {
        let known = installation::read(&self.pool).await.unwrap_or_default();
        let why = match failure {
            Failure::NoDatabase(_) => return,
            Failure::TooOld(error) => {
                tracing::error!(error, ran = known.ran, "can't use this database");
                self.gate.show(Phase::TooOld { needs: known.needs });
                return;
            }
            Failure::Again(why) => {
                tracing::error!(
                    why = why.slug(),
                    "this release's upgrade failed before on the same data: not trying again \
                     until someone asks"
                );
                why
            }
            Failure::Now(why, error) => {
                tracing::error!(why = why.slug(), error, "the upgrade failed");
                let (pool, release) = (&self.pool, self.release.as_str());
                if let Err(e) = installation::failed(pool, release, None, why.slug()).await {
                    tracing::error!(error = %e, "can't save the failure");
                }
                // For History; a failed migration is there already.
                if matches!(why, Why::NoManager | Why::Backup)
                    && let Err(e) = upgrade::record_failure(pool, release, None, &error).await
                {
                    tracing::error!(error = %e, "can't record the failure");
                }
                why
            }
        };
        self.gate.show(Phase::Failed {
            why,
            works_with: self.works_with(known.ran).await,
        });
    }

    /// A release that runs on the database as it is.
    async fn works_with(&self, ran: Option<String>) -> Option<String> {
        if ran.is_some() {
            return ran;
        }
        let mut db = self.pool.acquire().await.ok()?;
        let schema = upgrade::plan(&mut db, self.migrator).await.ok()?.applied?;
        self.versions.range(schema)
    }
}

#[cfg(test)]
mod tests;
