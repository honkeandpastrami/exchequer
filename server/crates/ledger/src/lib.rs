//! The ledger core of Exchequer (design §3): exact numbers, commodities,
//! parties and the settlement tree, accounts, and transactions whose kind is
//! derived from who is on each side. Pure logic: no I/O, no database.

pub mod account;
pub mod account_number;
pub mod amount;
pub mod book;
pub mod commodity;
pub mod discrepancy;
pub mod ids;
pub mod month;
pub mod party;
pub mod query;
pub mod resolution;
pub mod settlement;
pub mod transaction;
pub mod valuation;

pub use account::{Account, AccountKind, Counterparty, SystemCounterparty};
pub use account_number::AccountNumber;
pub use amount::{Amount, NumberError, Rate};
pub use book::Book;
pub use commodity::{Commodity, CommodityKind};
pub use ids::*;
pub use month::Month;
pub use party::{Party, PartyKind, SettlementTree};
pub use transaction::{Classified, Kind, Leg, Lookup, Side, Split, SplitError, Transaction};
