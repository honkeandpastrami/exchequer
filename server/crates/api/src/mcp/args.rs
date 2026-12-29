//! What the tools take. The comments are what an agent reads.
#![allow(
    clippy::disallowed_types,
    reason = "the code serde makes for `flatten` names them; nothing here is a number of money"
)]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::api::Params;
use crate::query::{BucketName, GroupBy, KindName};
use crate::staging::Decision;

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
    /// Recurring expenses or income they pay; `none` for those that pay none.
    #[serde(default)]
    pub recurring: Vec<String>,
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
pub struct RecurringOf {
    /// One, by name: with all its due dates.
    pub recurring: Option<String>,
    /// With `to`: a report by period instead, from this day.
    pub from: Option<String>,
    /// It can be in the future.
    pub to: Option<String>,
    /// The report's periods (default: `month`).
    pub bucket: Option<BucketName>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SettlementOf {
    /// `YYYY-MM` (default: this month).
    pub month: Option<String>,
    /// Only what's between this party and another.
    pub party: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct Sets {
    /// One set, by ID: with what it changes.
    pub id: Option<Uuid>,
    /// With `id`: every row of its file, not only those needing attention.
    #[serde(default)]
    pub all_rows: bool,
    #[serde(flatten)]
    pub page: Page,
}

#[derive(Deserialize, JsonSchema)]
pub struct NewSet {
    /// What the set is for, in a few words. Needed without a file.
    pub title: Option<String>,
    /// A bank file to put in it.
    pub file: Option<BankFile>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BankFile {
    pub name: String,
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

/// What to change in a set. If one thing can't be changed, nothing is. What's
/// created can be named by everything else here.
#[derive(Deserialize, JsonSchema)]
pub struct EditSet {
    /// The set's ID.
    pub id: Uuid,
    /// A new title.
    pub title: Option<String>,
    #[serde(default)]
    pub parties: Vec<PartyChange>,
    #[serde(default)]
    pub commodities: Vec<CommodityChange>,
    #[serde(default)]
    pub accounts: Vec<AccountChange>,
    #[serde(default)]
    pub categories: Vec<NameChange>,
    #[serde(default)]
    pub counterparties: Vec<NameChange>,
    #[serde(default)]
    pub tags: Vec<NameChange>,
    #[serde(default)]
    pub recurring: Vec<RecurringChange>,
    #[serde(default)]
    pub transactions: Vec<TransactionChange>,
    #[serde(default)]
    pub prices: Vec<PriceChange>,
    #[serde(default)]
    pub balance_checks: Vec<CheckChange>,
    /// Months' stipends and who funds each business.
    #[serde(default)]
    pub settlements: Vec<SettlementChange>,
    /// The accounts of the file's statements.
    #[serde(default)]
    pub statements: Vec<StatementAccount>,
    /// Rows of the file: up to 500.
    #[serde(default)]
    pub rows: Vec<EditRow>,
}

/// `create`, `update` and `delete` are what committing the set will do.
/// `discard` takes what the set does to it back out of the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Do {
    Create,
    Update,
    Delete,
    Discard,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NameChange {
    pub action: Do,
    pub name: String,
    /// With `update`.
    pub new_name: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartyChange {
    pub action: Do,
    pub name: String,
    /// With `update`.
    pub new_name: Option<String>,
    /// With `create`: `person`, `business` or `household`.
    pub kind: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommodityChange {
    pub action: Do,
    pub code: String,
    /// With `update`.
    pub new_code: Option<String>,
    /// `fiat`, `security`, `fund`, `crypto` or `other`.
    pub kind: Option<String>,
    /// Decimals its amounts can have. Can only increase.
    pub precision: Option<u32>,
}

/// An account. What's left out of an update stays.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccountChange {
    pub action: Do,
    /// `Owner · Name`, or the name alone if only one has it. With `create`,
    /// the new one's name alone.
    pub account: String,
    /// With `create`: the party it belongs to.
    pub owner: Option<String>,
    /// With `update`.
    pub new_name: Option<String>,
    /// `checking`, `savings`, `credit_card`, `brokerage`, `mortgage` or
    /// `other`.
    pub kind: Option<String>,
    pub liquid: Option<bool>,
    /// Hidden from everyday views.
    pub archived: Option<bool>,
    /// Only for a credit card.
    pub credit_limit: Option<Limit>,
    /// What it held when tracking it started: the whole list, one per
    /// commodity.
    pub opening_balances: Option<Vec<Opening>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    /// A decimal string.
    pub amount: String,
    /// Default: USD.
    pub commodity: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Opening {
    /// `YYYY-MM-DD`, not later than the account's first transaction.
    pub date: String,
    /// As the bank shows it: what's owed on a card or mortgage is positive.
    pub amount: String,
    /// Default: USD.
    pub commodity: Option<String>,
}

/// What something recurring is expected to be from a day on, until the next
/// one's.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AmountFrom {
    /// `YYYY-MM-DD`
    pub from: String,
    /// A positive decimal string.
    pub amount: String,
    /// As `get_recurring` shows it: what a payment changed it to, expected
    /// from the next due date on.
    #[serde(default)]
    pub paid: bool,
}

/// A recurring expense or income: rent, a subscription, a salary. It says
/// what to expect and never makes a transaction. What's left out of an update
/// stays.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecurringChange {
    pub action: Do,
    pub name: String,
    /// With `update`.
    pub new_name: Option<String>,
    /// With `create`: `expense` or `income`.
    pub kind: Option<String>,
    /// With `create`: what's expected, a positive decimal string. Once a new
    /// price is paid, that's expected.
    pub amount: Option<String>,
    /// With `update`: every amount and from when, past ones included, in
    /// place of those `get_recurring` shows. Past due dates expect what these
    /// say.
    pub amounts: Option<Vec<AmountFrom>>,
    /// With `create` (default: USD).
    pub commodity: Option<String>,
    /// When it's due: an iCalendar recurrence rule, such as
    /// `FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR`. Its end goes in `ends`.
    pub rule: Option<String>,
    /// `YYYY-MM-DD`. The rule counts from it.
    pub first_due: Option<String>,
    /// Nothing is due after this day; `none` for no end.
    pub ends: Option<String>,
    /// What its payments usually are; `none` to clear one.
    pub counterparty: Option<String>,
    pub category: Option<String>,
    pub purpose: Option<String>,
    /// With `create`: also match the past transactions that paid it (default:
    /// `true`).
    pub match_past: Option<bool>,
}

/// A transaction. What's left out of an update stays.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransactionChange {
    pub action: Do,
    /// As the tools show it. Not with `create`: the answer has the new ID.
    pub id: Option<Uuid>,
    /// `YYYY-MM-DD`.
    pub date: Option<String>,
    pub description: Option<String>,
    /// Empty to clear them.
    pub notes: Option<String>,
    /// The whole list. New ones are created.
    pub tags: Option<Vec<String>>,
    /// The whole list.
    pub splits: Option<Vec<SplitOf>>,
}

/// Money moved from one side to the other. A side is one of the household's
/// accounts or an outside counterparty; with neither, it's outside and
/// unknown. An expense or income needs a category and a purpose; a transfer
/// has neither.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SplitOf {
    pub from_account: Option<String>,
    pub from_counterparty: Option<String>,
    pub to_account: Option<String>,
    pub to_counterparty: Option<String>,
    /// Positive, a decimal string.
    pub amount: String,
    /// Default: USD.
    pub commodity: Option<String>,
    /// For a conversion: what arrives, if not the same.
    pub to_amount: Option<String>,
    pub to_commodity: Option<String>,
    pub category: Option<String>,
    /// The party the money was for.
    pub purpose: Option<String>,
    /// The recurring expense or income it pays, if any.
    pub recurring: Option<String>,
    pub description: Option<String>,
    /// For a payment between parties: the month it settles, `YYYY-MM`.
    pub settles: Option<String>,
}

/// What one of `base` was worth in `quote` at the end of a day.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PriceChange {
    pub action: Do,
    pub base: String,
    pub quote: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// A decimal string.
    pub rate: Option<String>,
}

/// A balance the bank showed. One already recorded is reconciled or deleted,
/// never edited.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckChange {
    pub action: Do,
    /// As get_balance_checks has it. Not with `create`: the answer has the
    /// new ID.
    pub id: Option<Uuid>,
    pub account: Option<String>,
    /// Default: USD.
    pub commodity: Option<String>,
    /// `YYYY-MM-DD` (default: today).
    pub date: Option<String>,
    /// As the bank shows it: what's owed on a card or mortgage is positive.
    pub amount: Option<String>,
    /// `true` corrects the account's balance to the bank's, for a difference
    /// nothing explains; `false` undoes that.
    pub reconcile: Option<bool>,
}

/// A month's parameters.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettlementChange {
    /// `YYYY-MM`.
    pub month: String,
    /// The whole list: what the household owes each person for the month.
    pub stipends: Option<Vec<StipendOf>>,
    /// Takes what the set does to the month back out of the set.
    #[serde(default)]
    pub discard: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StipendOf {
    pub party: String,
    /// In USD, a decimal string.
    pub amount: String,
}

/// Which account a statement of the file is for. Its rows are matched and
/// given suggestions again.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatementAccount {
    /// The statement's position in the file (default 0, the first).
    #[serde(default)]
    pub statement: i16,
    /// `Owner · Name`, or the name alone if only one has it.
    pub account: String,
}

/// A row of the file, and what to change on it: what's left out stays as it
/// is. What the bank says (date, amount, description) can't be changed.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditRow {
    /// As get_staging has it.
    #[serde(default)]
    pub statement: i16,
    /// As get_staging has it.
    pub position: i32,
    /// `add` it, or `omit` it: leave it out. For a transfer pair, `add`
    /// makes one transfer of both rows, and `add_separately` two
    /// transactions.
    pub decision: Option<Decision>,
    /// The transaction's tags, replacing the row's. New ones are created.
    pub tags: Option<Vec<String>>,
    /// Who's on the other side: one that exists or the set creates, or
    /// `none` for someone unknown.
    pub counterparty: Option<String>,
    /// The other side when it's one of the household's accounts, instead of
    /// `counterparty`.
    pub transfer_account: Option<String>,
    /// One that exists or the set creates.
    pub category: Option<String>,
    /// The party the money was for.
    pub purpose: Option<String>,
    /// The recurring expense or income it pays, or `none`.
    pub recurring: Option<String>,
    /// Splits the row in two or more parts, each with labels of its own,
    /// instead of the row's.
    pub splits: Option<Vec<Part>>,
    /// Fields to put back as they were before anyone set them.
    #[serde(default)]
    pub reset: Vec<Resettable>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Resettable {
    Decision,
    Tags,
    Counterparty,
    Category,
    Purpose,
    Recurring,
    Splits,
}

/// Part of a row. An expense or income needs a category and a purpose; a
/// transfer has neither.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// Positive, a decimal string; the parts add up to the row's amount.
    pub amount: String,
    pub counterparty: Option<String>,
    pub transfer_account: Option<String>,
    pub category: Option<String>,
    pub purpose: Option<String>,
    pub recurring: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct OneSet {
    /// The set's ID.
    pub id: Uuid,
}

#[derive(Deserialize, JsonSchema)]
pub struct HistoryOf {
    /// Only what changed this transaction, by ID.
    pub transaction: Option<Uuid>,
    #[serde(flatten)]
    pub page: Page,
}
