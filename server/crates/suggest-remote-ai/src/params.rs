//! Remote AI's parameters: how much of the ledger the
//! decision model is shown per question. Changing one changes what it's
//! asked: it's then a new version of the questions ([`crate::QUESTIONS`]).

use time::Duration;

/// The version of the questions in use, one of [`crate::QUESTIONS`].
pub const IN_USE: u32 = 4;

/// Similar past transactions shown per row.
pub const SIMILAR: usize = 10;
/// Of how many similar past transactions wrong suggestions are looked for, and
/// how many are shown.
pub const ALIKE: usize = 50;
pub const CORRECTIONS: usize = 5;
/// The level before's likeliest values shown per label.
pub const LIKELIEST: usize = 3;
/// A counterparty at least this likely, per mille, is taken for the row's
/// merchant.
pub const LIKELY: u16 = 500;
/// Values shown per label of a merchant's past transactions.
pub const MERCHANT: usize = 4;
/// Values an option says it's mistaken for.
pub const CONFUSED: usize = 2;
/// Counterparty candidates offered per row.
pub const CANDIDATES: usize = 10;
/// A statement's rows shown, spread over it.
pub const STATEMENT_ROWS: usize = 8;
/// What "usual" covers: the year before the ledger's latest transaction.
pub const USUAL: Duration = Duration::days(365);
/// An account's usage: its last six months.
pub const USAGE: Duration = Duration::days(183);
/// Bank texts' length shown.
pub const TEXT: usize = 100;
