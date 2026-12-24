//! Every store integration test, as one binary. Needs the dev database:
//! `just db-up`.

mod migrations;
mod schema;
mod upgrade;
