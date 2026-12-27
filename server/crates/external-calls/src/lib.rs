//! External calls: the only place household data leaves the
//! server, and only while handling a request.
//!
//! - [`decision`]: a decision model on Azure AI Foundry (remote AI).
//! - [`identity`]: the identity document of an AI agent signing in. Nothing
//!   about the household is sent.
//! - [`prices`]: price sources: Tiingo and the ECB's
//!   reference rates. Nothing about the household is sent: only commodity
//!   codes and dates.

pub mod decision;
pub mod identity;
pub mod prices;

#[cfg(test)]
mod test_server;
