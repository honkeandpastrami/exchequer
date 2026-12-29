//! `/api/v1/recurring`: what's expected to be paid or received again and
//! again, and the transactions that paid it, split by split. It never makes
//! a transaction.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use ledger::recurring::{Expectation, Schedule, Standing, Status, Unit, standing};
use ledger::{Amount, recurring as rules};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use store::audit::Action;
use store::recurring::{LooseRow, PaymentRow, RecurringRow};
use suggest::Value;
use suggest_local_ai::recurring as local;
use time::{Date, Duration};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::auth::Principal;
use crate::common::{Snapshot, audit, delete_error, id_cursor, nullable, valid_name, write_error};
use crate::conventions::{IfMatch, Page, PageParams, etag};
use crate::problem::{Json, Path, Problem, Query};
use crate::transactions::set_recurring;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(draft))
        .routes(routes!(get, update, delete))
}

/// Nothing is due before this year.
const FIRST_YEAR: i32 = 1970;
/// The most due dates of each the list has: the latest.
const LISTED_DUES: usize = 24;

// ------------------------------------------------------------- Schemas ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecurringKind {
    Expense,
    Income,
}

impl RecurringKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Expense => "expense",
            Self::Income => "income",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, Problem> {
        match s {
            "expense" => Ok(Self::Expense),
            "income" => Ok(Self::Income),
            _ => Err(Problem::internal()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecurringUnit {
    Day,
    Week,
    Month,
    Year,
}

impl RecurringUnit {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    fn parse(s: &str) -> Result<Self, Problem> {
        [Self::Day, Self::Week, Self::Month, Self::Year]
            .into_iter()
            .find(|u| u.as_str() == s)
            .ok_or_else(Problem::internal)
    }

    const fn rule(self) -> Unit {
        match self {
            Self::Day => Unit::Day,
            Self::Week => Unit::Week,
            Self::Month => Unit::Month,
            Self::Year => Unit::Year,
        }
    }

    const fn of(u: Unit) -> Self {
        match u {
            Unit::Day => Self::Day,
            Unit::Week => Self::Week,
            Unit::Month => Self::Month,
            Unit::Year => Self::Year,
        }
    }
}

/// A recurring expense or income.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Recurring {
    id: Uuid,
    name: String,
    kind: RecurringKind,
    commodity_id: Uuid,
    /// Expected on the due dates from `amount_from` on, until one is paid;
    /// then, what was last paid.
    #[schema(value_type = String)]
    amount: Amount,
    amount_from: Date,
    /// Due every so many `unit`s, from `first_due` on. One on the 31st is due
    /// on the last day of shorter months.
    every: u16,
    unit: RecurringUnit,
    first_due: Date,
    /// Nothing is due after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ends: Option<Date>,
    /// What its payments usually are.
    #[serde(skip_serializing_if = "Option::is_none")]
    counterparty_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose_id: Option<Uuid>,
    #[serde(skip)]
    version: i64,
}

impl TryFrom<RecurringRow> for Recurring {
    type Error = Problem;

    fn try_from(r: RecurringRow) -> Result<Self, Problem> {
        Ok(Self {
            id: r.id,
            name: r.name,
            kind: RecurringKind::parse(&r.kind)?,
            commodity_id: r.commodity_id,
            amount: Amount::from_decimal(r.amount),
            amount_from: r.amount_from,
            every: u16::try_from(r.every).map_err(|_| Problem::internal())?,
            unit: RecurringUnit::parse(&r.unit)?,
            first_due: r.first_due,
            ends: r.ends,
            counterparty_id: r.counterparty_id,
            category_id: r.category_id,
            purpose_id: r.purpose_id,
            version: r.version,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DueStatus {
    Paid,
    /// Due today or later.
    Upcoming,
    /// Due already, but its account has nothing that recent yet.
    Unknown,
    /// Not paid, and its account has later transactions.
    Late,
    /// Not paid, and a later one was.
    Skipped,
}

impl From<Status> for DueStatus {
    fn from(s: Status) -> Self {
        match s {
            Status::Paid => Self::Paid,
            Status::Upcoming => Self::Upcoming,
            Status::Unknown => Self::Unknown,
            Status::Late => Self::Late,
            Status::Skipped => Self::Skipped,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecurringStanding {
    /// Nothing is late.
    Current,
    Late,
    /// Several in a row weren't paid.
    LooksEnded,
    Ended,
}

impl From<Standing> for RecurringStanding {
    fn from(s: Standing) -> Self {
        match s {
            Standing::Current => Self::Current,
            Standing::Late => Self::Late,
            Standing::LooksEnded => Self::LooksEnded,
            Standing::Ended => Self::Ended,
        }
    }
}

/// A transaction that paid it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RecurringPayment {
    pub(crate) transaction_id: Uuid,
    pub(crate) date: Date,
    /// The splits of it that did, added up.
    #[schema(value_type = String)]
    pub(crate) amount: Amount,
}

impl From<&PaymentRow> for RecurringPayment {
    fn from(p: &PaymentRow) -> Self {
        Self {
            transaction_id: p.transaction_id,
            date: p.date,
            amount: Amount::from_decimal(p.amount),
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RecurringDue {
    pub(crate) date: Date,
    #[schema(value_type = String)]
    pub(crate) expected: Amount,
    pub(crate) status: DueStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) payment: Option<RecurringPayment>,
}

/// One, and what became of each due date.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringState {
    #[serde(flatten)]
    item: Recurring,
    standing: RecurringStanding,
    /// Oldest first, through the next one to pay. In a list, only the last
    /// 24.
    dues: Vec<RecurringDue>,
    /// What paid it with no due date for it: one too many.
    extra: Vec<RecurringPayment>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRecurring {
    name: String,
    kind: RecurringKind,
    commodity_id: Uuid,
    /// Positive.
    #[schema(value_type = String)]
    amount: Amount,
    /// `first_due` if omitted; today, with `match_past`.
    amount_from: Option<Date>,
    every: u16,
    unit: RecurringUnit,
    first_due: Date,
    ends: Option<Date>,
    counterparty_id: Option<Uuid>,
    category_id: Option<Uuid>,
    purpose_id: Option<Uuid>,
    /// Also match the past transactions that paid it, as far as they can be
    /// told: same other side, near a due date, a similar amount.
    #[serde(default)]
    pub(crate) match_past: bool,
}

/// Fields left out stay as they are.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecurringEdit {
    name: Option<String>,
    /// Positive.
    #[schema(value_type = Option<String>)]
    amount: Option<Amount>,
    /// Today if omitted and the amount changes. Due dates before it still
    /// expect what they did.
    amount_from: Option<Date>,
    every: Option<u16>,
    unit: Option<RecurringUnit>,
    first_due: Option<Date>,
    /// `null`: no end.
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Date>, nullable)]
    ends: Option<Option<Date>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Uuid>, nullable)]
    counterparty_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Uuid>, nullable)]
    category_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<Uuid>, nullable)]
    purpose_id: Option<Option<Uuid>>,
}

/// What a new one from a transaction would be, going by the transactions
/// like it.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringDraft {
    name: String,
    kind: RecurringKind,
    commodity_id: Uuid,
    #[schema(value_type = String)]
    amount: Amount,
    every: u16,
    unit: RecurringUnit,
    first_due: Date,
    #[serde(skip_serializing_if = "Option::is_none")]
    counterparty_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose_id: Option<Uuid>,
    /// Those that would have paid it, oldest first.
    payments: Vec<RecurringPayment>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DraftParams {
    transaction_id: Uuid,
    /// Which of its splits, from 0.
    #[serde(default)]
    split: i16,
}

// ------------------------------------------------------- Expectations ----

/// One, with what paid it: everything that's worked out from.
pub(crate) struct Tracked {
    pub(crate) row: RecurringRow,
    /// By date.
    pub(crate) payments: Vec<PaymentRow>,
    /// The last day the account that last paid it has anything.
    known_to: Option<Date>,
}

/// Every one, or only `ids`, with what paid it.
pub(crate) async fn tracked(
    db: &mut PgConnection,
    ids: Option<&[Uuid]>,
) -> Result<Vec<Tracked>, Problem> {
    let rows = store::recurring::list(&mut *db, ids).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut payments: HashMap<Uuid, Vec<PaymentRow>> = HashMap::new();
    for p in store::recurring::payments(&mut *db, ids).await? {
        payments.entry(p.recurring_id).or_default().push(p);
    }
    let known: HashMap<Uuid, Date> = store::recurring::known_to(&mut *db)
        .await?
        .into_iter()
        .collect();
    Ok(rows
        .into_iter()
        .map(|row| {
            let payments = payments.remove(&row.id).unwrap_or_default();
            let known_to = payments
                .last()
                .and_then(|p| known.get(&p.account_id).copied());
            Tracked {
                row,
                payments,
                known_to,
            }
        })
        .collect())
}

fn schedule(r: &RecurringRow) -> Result<Schedule, Problem> {
    Ok(Schedule {
        first: r.first_due,
        every: u16::try_from(r.every).map_err(|_| Problem::internal())?,
        unit: RecurringUnit::parse(&r.unit)?.rule(),
        ends: r.ends,
    })
}

impl Tracked {
    /// Every due date through `through`.
    fn worked_out(&self, today: Date, through: Date) -> Result<Vec<rules::Due>, Problem> {
        let payments: Vec<rules::Payment> = self
            .payments
            .iter()
            .map(|p| rules::Payment {
                date: p.date,
                amount: Amount::from_decimal(p.amount),
            })
            .collect();
        let amounts: Vec<(Date, Amount)> = self
            .row
            .amounts()
            .into_iter()
            .map(|(from, a)| (from, Amount::from_decimal(a)))
            .collect();
        Ok(Expectation {
            schedule: schedule(&self.row)?,
            amounts: &amounts,
            payments: &payments,
            known_to: self.known_to,
        }
        .dues(today, through))
    }

    fn shown(&self, due: &rules::Due) -> RecurringDue {
        RecurringDue {
            date: due.date,
            expected: due.expected,
            status: due.status.into(),
            payment: due.payment.map(|p| (&self.payments[p]).into()),
        }
    }

    /// Every due date through `through`, as the API shows it.
    pub(crate) fn dues(&self, today: Date, through: Date) -> Result<Vec<RecurringDue>, Problem> {
        let dues = self.worked_out(today, through)?;
        Ok(dues.iter().map(|d| self.shown(d)).collect())
    }

    fn state(self, today: Date, most: usize) -> Result<RecurringState, Problem> {
        let schedule = schedule(&self.row)?;
        let through = (today + Duration::days(2 * schedule.days())).max(self.row.first_due);
        let mut dues = self.worked_out(today, through)?;
        if let Some(next) = dues.iter().position(|d| d.status == Status::Upcoming) {
            let paid = dues.iter().rposition(|d| d.status == Status::Paid);
            dues.truncate(paid.map_or(next, |p| p.max(next)) + 1);
        }
        let paid: HashSet<usize> = dues.iter().filter_map(|d| d.payment).collect();
        let extra = self
            .payments
            .iter()
            .enumerate()
            .filter(|(i, _)| !paid.contains(i))
            .map(|(_, p)| p.into())
            .collect();
        let skip = dues.len().saturating_sub(most);
        Ok(RecurringState {
            standing: standing(&schedule, &dues, today).into(),
            dues: dues[skip..].iter().map(|d| self.shown(d)).collect(),
            extra,
            item: self.row.try_into()?,
        })
    }

    /// As the local matcher sees it. `names`: counterparties'.
    pub(crate) fn item(&self, names: &HashMap<Uuid, String>) -> Result<local::Item, Problem> {
        let r = &self.row;
        let income = r.kind == "income";
        Ok(local::Item {
            id: r.id,
            name: r.name.clone(),
            income,
            commodity: r.commodity_id,
            schedule: schedule(r)?,
            amounts: r.amounts(),
            counterparty: r.counterparty_id,
            category: r.category_id,
            purpose: r.purpose_id,
            counterparty_name: r.counterparty_id.and_then(|c| names.get(&c).cloned()),
            payments: self
                .payments
                .iter()
                .map(|p| local::Paid {
                    date: p.date,
                    amount: p.amount,
                    description: p.description.clone(),
                    account: Some(p.account_id),
                    commodity: r.commodity_id,
                    income,
                    side: r.counterparty_id.map(Value::Id),
                })
                .collect(),
        })
    }
}

/// The counterparties' names, by ID.
pub(crate) async fn names(db: &mut PgConnection) -> Result<HashMap<Uuid, String>, Problem> {
    let catalog = store::history::catalog(db).await?;
    Ok(catalog.counterparties.into_iter().collect())
}

/// An income or expense that pays nothing recurring, as the matcher sees it.
pub(crate) fn paid(l: &LooseRow) -> local::Paid {
    local::Paid {
        date: l.date,
        amount: l.amount,
        description: l.description.clone(),
        account: Some(l.account_id),
        commodity: l.commodity_id,
        income: l.kind == "income",
        side: Some(
            l.other_account_id
                .map_or_else(|| l.counterparty_id.into(), Value::Account),
        ),
    }
}

/// Matches the past transactions that paid one, as far as they can be told,
/// and records each.
pub(crate) async fn match_past(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    today: Date,
) -> Result<(), Problem> {
    let Some(t) = tracked(&mut *db, Some(&[id])).await?.pop() else {
        return Ok(());
    };
    let item = t.item(&names(&mut *db).await?)?;
    let loose = store::recurring::loose(&mut *db).await?;
    let payments: Vec<local::Paid> = loose.iter().map(paid).collect();
    let mut by_transaction: BTreeMap<Uuid, BTreeSet<i16>> = BTreeMap::new();
    for i in local::past(&item, &payments, today) {
        by_transaction
            .entry(loose[i].transaction_id)
            .or_default()
            .insert(loose[i].position);
    }
    for (transaction, splits) in by_transaction {
        set_recurring(db, principal, transaction, |position, was| {
            if splits.contains(&position) {
                Some(id)
            } else {
                was
            }
        })
        .await?;
    }
    Ok(())
}

// ------------------------------------------------------------ Changing ----

/// As the API shows it now, and its version; `None` if there's none. What
/// became of its due dates isn't in it.
pub(crate) async fn snapshot(db: &mut PgConnection, id: Uuid) -> Result<Option<Snapshot>, Problem> {
    let Some(row) = store::recurring::list(&mut *db, Some(&[id])).await?.pop() else {
        return Ok(None);
    };
    let item = Recurring::try_from(row)?;
    Snapshot::of(&item, item.version).map(Some)
}

/// Checks one and writes it.
async fn write(db: &mut PgConnection, r: &RecurringRow) -> Result<Recurring, Problem> {
    if !(1..=366).contains(&r.every) {
        return Err(Problem::invalid("every: 1 to 366"));
    }
    if r.first_due.year() < FIRST_YEAR {
        return Err(Problem::invalid(format!(
            "first_due: {FIRST_YEAR} or later"
        )));
    }
    if r.ends.is_some_and(|e| e < r.first_due) {
        return Err(Problem::invalid("ends: before first_due"));
    }
    let commodity = store::commodities::get_many(&mut *db, &[r.commodity_id])
        .await?
        .pop()
        .ok_or_else(|| Problem::invalid("commodity_id: no such commodity"))?;
    let amount = Amount::from_decimal(r.amount);
    if !amount.is_positive() {
        return Err(Problem::invalid("amount: must be positive"));
    }
    if amount.significant_scale() > u32::try_from(commodity.precision).unwrap_or(0) {
        return Err(Problem::invalid(format!(
            "amount: {} has at most {} decimals",
            commodity.code, commodity.precision
        )));
    }
    store::recurring::upsert(&mut *db, r)
        .await
        .map_err(|e| {
            write_error(e, || {
                format!("a recurring named {:?} already exists", r.name)
            })
        })?
        .try_into()
}

/// Creates one as `id`, with every check a `POST` makes, and records it.
/// Its past payments aren't matched here ([`match_past`]).
pub(crate) async fn create_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    req: NewRecurring,
    today: Date,
) -> Result<Recurring, Problem> {
    let row = RecurringRow {
        id,
        name: valid_name(&req.name)?.to_owned(),
        kind: req.kind.as_str().to_owned(),
        commodity_id: req.commodity_id,
        amount: req.amount.as_decimal(),
        amount_from: req
            .amount_from
            .unwrap_or(if req.match_past { today } else { req.first_due }),
        past_amounts: Vec::new(),
        past_amounts_from: Vec::new(),
        every: i16::try_from(req.every).unwrap_or(i16::MAX),
        unit: req.unit.as_str().to_owned(),
        first_due: req.first_due,
        ends: req.ends,
        counterparty_id: req.counterparty_id,
        category_id: req.category_id,
        purpose_id: req.purpose_id,
        version: 0,
    };
    let item = write(db, &row).await?;
    audit(
        db,
        principal,
        Action::Create,
        "recurring",
        id,
        None,
        Some(&item),
    )
    .await?;
    Ok(item)
}

/// Changes `id` from this version, with every check a `PATCH` makes, and
/// records it.
pub(crate) async fn update_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
    req: RecurringEdit,
    today: Date,
) -> Result<Recurring, Problem> {
    let before = locked(db, id, version).await?;
    let mut row = before.clone();
    if let Some(n) = &req.name {
        valid_name(n)?.clone_into(&mut row.name);
    }
    let amount = req.amount.map_or(row.amount, |a| a.as_decimal());
    let since = if amount == row.amount {
        row.amount_from
    } else {
        today
    };
    row.set_amount(amount, req.amount_from.unwrap_or(since));
    if let Some(e) = req.every {
        row.every = i16::try_from(e).unwrap_or(i16::MAX);
    }
    if let Some(u) = req.unit {
        u.as_str().clone_into(&mut row.unit);
    }
    row.first_due = req.first_due.unwrap_or(row.first_due);
    row.ends = req.ends.unwrap_or(row.ends);
    row.counterparty_id = req.counterparty_id.unwrap_or(row.counterparty_id);
    row.category_id = req.category_id.unwrap_or(row.category_id);
    row.purpose_id = req.purpose_id.unwrap_or(row.purpose_id);
    let after = write(db, &row).await?;
    let before = Recurring::try_from(before)?;
    audit(
        db,
        principal,
        Action::Update,
        "recurring",
        id,
        Some(&before),
        Some(&after),
    )
    .await?;
    Ok(after)
}

async fn locked(db: &mut PgConnection, id: Uuid, version: i64) -> Result<RecurringRow, Problem> {
    let row = store::recurring::lock(&mut *db, id)
        .await?
        .ok_or_else(Problem::not_found)?;
    if row.version == version {
        Ok(row)
    } else {
        Err(Problem::stale())
    }
}

/// Deletes `id` at this version, with every check a `DELETE` makes, and
/// records it. What paid it no longer does.
pub(crate) async fn delete_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
) -> Result<(), Problem> {
    let before = locked(db, id, version).await?;
    for p in store::recurring::payments(&mut *db, Some(&[id])).await? {
        set_recurring(db, principal, p.transaction_id, |_, was| {
            was.filter(|r| *r != id)
        })
        .await?;
    }
    store::recurring::delete(&mut *db, id)
        .await
        .map_err(delete_error)?;
    let before = Recurring::try_from(before)?;
    audit(
        db,
        principal,
        Action::Delete,
        "recurring",
        id,
        Some(&before),
        None,
    )
    .await
}

/// Undoes creating one, once what that matched is put back: refused if
/// something paid it since.
pub(crate) async fn undo_create(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
) -> Result<(), Problem> {
    let row = store::recurring::lock(&mut *db, id)
        .await?
        .ok_or_else(|| Problem::conflict("it was deleted since"))?;
    if !store::recurring::payments(&mut *db, Some(&[id]))
        .await?
        .is_empty()
    {
        return Err(Problem::conflict(format!(
            "{:?} changed since: a transaction pays it",
            row.name
        )));
    }
    delete_in(db, principal, id, row.version).await
}

// ------------------------------------------------------------ Handlers ----

fn respond(status: StatusCode, version: i64, item: impl Serialize) -> Response {
    (status, etag(version), axum::Json(item)).into_response()
}

/// List recurring expenses and income, with their due dates.
#[utoipa::path(get, path = "/recurring", tag = "recurring", security(("bearer" = [])),
    params(PageParams),
    responses((status = OK, body = Page<RecurringState>)))]
async fn list(
    State(state): State<AppState>,
    Query(page): Query<PageParams>,
) -> Result<axum::Json<Page<RecurringState>>, Problem> {
    let after = id_cursor(page.cursor.as_deref())?;
    let mut db = state.pool.acquire().await?;
    let mut all = tracked(&mut db, None).await?;
    all.retain(|t| after.is_none_or(|a| t.row.id > a));
    all.sort_by_key(|t| t.row.id);
    all.truncate(usize::try_from(page.limit() + 1).unwrap_or(usize::MAX));
    let items = all
        .into_iter()
        .map(|t| t.state(state.today(), LISTED_DUES))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(axum::Json(Page::from_rows(items, page.limit(), |r| {
        r.item.id.to_string()
    })))
}

/// Get one, with all its due dates.
#[utoipa::path(get, path = "/recurring/{id}", tag = "recurring", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = RecurringState, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn get(State(state): State<AppState>, Path(id): Path<Uuid>) -> Result<Response, Problem> {
    let mut db = state.pool.acquire().await?;
    let found = tracked(&mut db, Some(&[id]))
        .await?
        .pop()
        .ok_or_else(Problem::not_found)?;
    let version = found.row.version;
    let shown = found.state(state.today(), usize::MAX)?;
    Ok(respond(StatusCode::OK, version, shown))
}

/// What a new one would be, going by a transaction and those like it.
#[utoipa::path(get, path = "/recurring/draft", tag = "recurring", security(("bearer" = [])),
    params(DraftParams),
    responses((status = OK, body = RecurringDraft),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Not an income or expense, or already pays one", body = Problem, content_type = "application/problem+json")))]
async fn draft(
    State(state): State<AppState>,
    Query(p): Query<DraftParams>,
) -> Result<axum::Json<RecurringDraft>, Problem> {
    let mut db = state.pool.acquire().await?;
    store::transactions::get(&mut db, p.transaction_id, false)
        .await?
        .ok_or_else(Problem::not_found)?;
    let loose = store::recurring::loose(&mut *db).await?;
    let seed = loose
        .iter()
        .position(|l| l.transaction_id == p.transaction_id && l.position == p.split)
        .ok_or_else(|| {
            Problem::conflict("it isn't an income or expense, or already pays something recurring")
        })?;
    let payments: Vec<local::Paid> = loose.iter().map(paid).collect();
    let found = local::pattern(seed, &payments);
    let last = &loose[found.payments.last().copied().unwrap_or(seed)];
    let names = names(&mut db).await?;
    let account = match last.other_account_id {
        Some(a) => store::accounts::get(&mut *db, a, false)
            .await?
            .map(|a| a.name),
        None => None,
    };
    Ok(axum::Json(RecurringDraft {
        name: account
            .or_else(|| last.counterparty_id.and_then(|c| names.get(&c).cloned()))
            .unwrap_or_else(|| last.description.chars().take(100).collect()),
        kind: RecurringKind::parse(&last.kind)?,
        commodity_id: last.commodity_id,
        amount: Amount::from_decimal(last.amount),
        every: found.schedule.every,
        unit: RecurringUnit::of(found.schedule.unit),
        first_due: found.schedule.first,
        counterparty_id: last.counterparty_id,
        category_id: last.category_id,
        purpose_id: last.purpose_id,
        payments: found
            .payments
            .iter()
            .map(|i| RecurringPayment {
                transaction_id: loose[*i].transaction_id,
                date: loose[*i].date,
                amount: Amount::from_decimal(loose[*i].amount),
            })
            .collect(),
    }))
}

/// Create a recurring expense or income.
#[utoipa::path(post, path = "/recurring", tag = "recurring", security(("bearer" = [])),
    request_body = NewRecurring,
    responses((status = CREATED, body = Recurring, headers(("ETag" = String), ("Location" = String))),
              (status = CONFLICT, body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn create(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<NewRecurring>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let past = req.match_past;
    let id = Uuid::now_v7();
    let item = create_in(&mut tx, principal, id, req, state.today()).await?;
    if past {
        match_past(&mut tx, principal, id, state.today()).await?;
    }
    tx.commit().await?;
    let mut res = respond(StatusCode::CREATED, item.version, &item);
    if let Ok(loc) = format!("/api/v1/recurring/{id}").parse() {
        res.headers_mut().insert(header::LOCATION, loc);
    }
    Ok(res)
}

/// Change some of its fields.
#[utoipa::path(patch, path = "/recurring/{id}", tag = "recurring", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    request_body = RecurringEdit,
    responses((status = OK, body = Recurring, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_FAILED, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_REQUIRED, body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn update(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(req): Json<RecurringEdit>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let after = update_in(&mut tx, principal, id, version, req, state.today()).await?;
    tx.commit().await?;
    Ok(respond(StatusCode::OK, after.version, &after))
}

/// Delete one. The transactions that paid it stay, and no longer do.
#[utoipa::path(delete, path = "/recurring/{id}", tag = "recurring", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_FAILED, body = Problem, content_type = "application/problem+json")))]
async fn delete(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> Result<StatusCode, Problem> {
    let mut tx = state.pool.begin().await?;
    delete_in(&mut tx, principal, id, version).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
