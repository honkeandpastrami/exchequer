//! Postgres access for Exchequer. The schema lives in `server/migrations/`
//! and is compiled into the binary.

pub use sqlx::PgPool;

/// Every schema migration, embedded at compile time. The server applies them
/// at startup, with [`upgrade::run`].
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

/// Version of the newest migration built into this binary.
#[must_use]
pub fn schema_version() -> i64 {
    MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0)
}

pub mod account_numbers;
pub mod accounts;
pub mod agents;
pub mod audit;
pub mod balance_checks;
pub mod categories;
pub mod commodities;
pub mod counterparties;
pub mod evaluations;
pub mod history;
pub mod idempotency;
pub mod import_batches;
pub mod imports;
pub mod installation;
pub mod jobs;
pub mod learned;
pub mod opening_balances;
pub mod parties;
pub mod prices;
pub mod recurring;
pub mod settlements;
pub mod sign_in;
pub mod staged_changes;
pub mod tags;
pub mod tokens;
pub mod transactions;
pub mod undo;
pub mod upgrade;
pub mod users;
