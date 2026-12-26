//! What the tools take. The comments are what an agent reads.
#![allow(
    clippy::disallowed_types,
    reason = "the code serde makes for `flatten` names them; nothing here is a number of money"
)]

use schemars::JsonSchema;
use serde::Deserialize;
use uuid::Uuid;

use super::api::Params;
use crate::query::{BucketName, GroupBy, KindName};

const DEFAULT_PAGE: u32 = 50;
const MAX_PAGE: u32 = 200;

#[derive(Deserialize, JsonSchema)]
pub struct Nothing {}

/// Which transactions count. Filters combine with AND, the values in one
/// with OR.
#[derive(Deserialize, JsonSchema)]
pub struct Filter {
    /// First day, inclusive (`YYYY-MM-DD`).
    pub from: Option<String>,
    /// Last day, inclusive.
    pub to: Option<String>,
    /// Text in a description or notes, any case.
    pub text: Option<String>,
    /// Accounts: `Owner · Name`, or the name alone if only one has it.
    #[serde(default)]
    pub account: Vec<String>,
    /// Parties whose accounts.
    #[serde(default)]
    pub owner: Vec<String>,
    /// Categories; `none` for uncategorized.
    #[serde(default)]
    pub category: Vec<String>,
    /// Outside parties; `none` for no counterparty: unknown, a transfer, a
    /// conversion or an adjustment.
    #[serde(default)]
    pub counterparty: Vec<String>,
    /// Parties the money was for.
    #[serde(default)]
    pub purpose: Vec<String>,
    #[serde(default)]
    pub tag: Vec<String>,
    /// Currency or security codes.
    #[serde(default)]
    pub commodity: Vec<String>,
    #[serde(default)]
    pub kind: Vec<KindName>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Page {
    /// Items per page (default 50, at most 200).
    pub limit: Option<u32>,
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
}

impl Page {
    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE)
    }

    pub fn params(&self) -> Params {
        Params::default()
            .with("limit", self.limit())
            .maybe("cursor", self.cursor.as_ref())
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct Search {
    #[serde(flatten)]
    pub filter: Filter,
    #[serde(flatten)]
    pub page: Page,
}

#[derive(Deserialize, JsonSchema)]
pub struct One {
    /// The transaction's ID.
    pub id: Uuid,
}

#[derive(Deserialize, JsonSchema)]
pub struct Summary {
    #[serde(flatten)]
    pub filter: Filter,
    /// One row per combination of these, and always per commodity.
    #[serde(default)]
    pub group_by: Vec<GroupBy>,
    /// Also one row per period, named by its first day.
    pub bucket: Option<BucketName>,
}

#[derive(Deserialize, JsonSchema)]
pub struct BalancesOf {
    /// The day whose end the balances are at (default: today).
    pub date: Option<String>,
    /// With `bucket`: balances over time, from this day to `date`, at the
    /// end of each period.
    pub from: Option<String>,
    pub bucket: Option<BucketName>,
    /// Accounts (default: all).
    #[serde(default)]
    pub account: Vec<String>,
    /// A currency's code: also what each balance is worth in it, and the
    /// total.
    pub value_in: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Checks {
    /// One check, by ID: with the likely causes of its difference, and the
    /// transactions they involve.
    pub id: Option<Uuid>,
    /// Only this account's.
    pub account: Option<String>,
    /// Only those that still disagree with the bank.
    pub open: Option<bool>,
    #[serde(flatten)]
    pub page: Page,
}

#[derive(Deserialize, JsonSchema)]
pub struct SettlementOf {
    /// `YYYY-MM` (default: this month).
    pub month: Option<String>,
    /// Only what's between this party and another.
    pub party: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Imports {
    /// One import, by ID: with its rows.
    pub id: Option<Uuid>,
    /// With `id`: every row, not only those needing attention.
    #[serde(default)]
    pub all_rows: bool,
    #[serde(flatten)]
    pub page: Page,
}

#[derive(Deserialize, JsonSchema)]
pub struct NewImport {
    /// The file's name, which the import goes by.
    pub file_name: String,
    /// The file's text, unchanged. For a CSV you write: one account's
    /// transactions in USD, under a header row `Date,Description,Amount`,
    /// with dates as `YYYY-MM-DD` and negative amounts for money leaving the
    /// account. Add a `Reference` column if each has a unique ID.
    pub content: String,
    /// The account it's for, if you know: `Owner · Name`, or the name alone
    /// if only one has it. The person reviewing confirms it. Not for a file
    /// with several accounts.
    pub account: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct HistoryOf {
    /// Only what changed this transaction, by ID.
    pub transaction: Option<Uuid>,
    #[serde(flatten)]
    pub page: Page,
}
