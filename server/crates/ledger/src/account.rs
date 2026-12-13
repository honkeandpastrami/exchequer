//! Accounts (yours) and counterparties (everyone else), design §3.1.

use crate::ids::{AccountId, CounterpartyId, PartyId};

/// Affects display only (sign convention, icon); never the kind of a split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    Checking,
    Savings,
    CreditCard,
    Brokerage,
    Mortgage,
    Other,
}

/// Something of yours that holds value, in any number of commodities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    pub kind: AccountKind,
    /// Who the account belongs to (design §4.1).
    pub owner: PartyId,
    /// Checking, savings and cards are liquid; brokerages are not.
    /// Activity inside a non-liquid account is never shared (design §4.1).
    pub liquid: bool,
}

/// Counterparties the system creates itself, known by this, never by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemCounterparty {
    OpeningBalances,
    Reconciliation,
    /// Cash withdrawn or deposited, no one named: an ordinary counterparty
    /// to the ledger.
    Cash,
}

impl SystemCounterparty {
    /// Whether a split with it sets or corrects a balance (design §3.2).
    #[must_use]
    pub const fn adjusts(self) -> bool {
        matches!(self, Self::OpeningBalances | Self::Reconciliation)
    }
}

/// Anyone outside the household. Has no direction: the same store is where
/// you spend and who refunds you.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counterparty {
    pub id: CounterpartyId,
    pub name: String,
    pub system: Option<SystemCounterparty>,
}
