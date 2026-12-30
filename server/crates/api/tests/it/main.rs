//! Every API integration test, as one binary: one link of `api` instead of
//! one per file, and all the tests run in parallel. Needs `just db-up`.

mod common;

mod account_numbers;
mod adjustments;
mod agents;
mod auth;
mod backups;
mod balance_checks;
mod import_batches;
mod import_commit;
mod import_suggestions;
mod imports;
mod jobs;
mod mcp;
mod opening_balances;
mod operations;
mod parties;
mod passkeys;
mod prices;
mod recurring;
mod reference;
mod remote_ai;
mod reports;
mod settlements;
mod staging;
mod transactions;
mod transfers;
mod undo;
mod upgrades;
mod web;
