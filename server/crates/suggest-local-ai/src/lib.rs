//! Local AI: suggestion methods that learn from the
//! ledger's labeled history, in process. Each is a [`suggest::Method`];
//! [`METHODS`] lists them, and [`params::IN_USE`] names the one in use. A new
//! one is compared with it on the ledger's own past
//! ([`suggest::evaluation`]), then named there or deleted.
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

/// Every local method.
pub static METHODS: [&dyn Method; 2] = [&lexical::LexicalKnn, &ranked::Ranked];

/// The method configuration names `id` (`<name>-v<version>`).
#[must_use]
pub fn method(id: &str) -> Option<&'static dyn Method> {
    METHODS.iter().copied().find(|m| m.id() == id)
}

/// The method in use by default, [`params::IN_USE`].
#[must_use]
pub fn in_use() -> &'static dyn Method {
    // The tests check that it's one of them.
    method(params::IN_USE).unwrap_or(METHODS[0])
}

#[cfg(test)]
mod tests;
