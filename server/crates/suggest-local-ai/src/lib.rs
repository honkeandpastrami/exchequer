//! Local AI: suggestion methods that learn from the
//! ledger's labeled history, in process. Each is a [`suggest::Method`];
//! [`METHODS`] lists them. One is in use, and a new one is added after it,
//! compared with it on the ledger's own past ([`suggest::evaluation`]), and
//! then put first or deleted.
//!
//! Similarity scores and calibration are floats; they never become money or
//! stored data: what's stored is a confidence, per mille.
#![allow(
    clippy::float_arithmetic,
    clippy::disallowed_types,
    clippy::cast_precision_loss,
    reason = "similarity and calibration are fractions; only per-mille integers leave the crate"
)]

pub mod calibrate;
pub mod lexical;
pub mod normalize;
pub mod params;
pub mod ranked;

use suggest::Method;

/// Every local method. The first is in use, unless the server's configuration
/// names another (`<name>-v<version>`).
pub static METHODS: [&dyn Method; 2] = [&lexical::LexicalKnn, &ranked::Ranked];

/// The method configuration names `id` (`<name>-v<version>`).
#[must_use]
pub fn method(id: &str) -> Option<&'static dyn Method> {
    METHODS.iter().copied().find(|m| m.id() == id)
}

#[cfg(test)]
mod tests;
