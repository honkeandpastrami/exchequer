//! `/api/v1/recurring`: what's expected to be paid or received again and
//! again, and the transactions that paid it, split by split. It never makes
//! a transaction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use ledger::recurring::{Expectation, Expected, Rule, Schedule, Standing, Status, standing};
use ledger::{Amount, recurring as rules};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use store::audit::Action;
use store::recurring::{LooseRow, PaymentRow, RecurringRow};
use suggest::{Facts, Label, Row, Suggester, Value};
use time::{Date, Duration, OffsetDateTime};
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
        .routes(routes!(dates))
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

/// What's expected from a day on, until the next one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecurringAmount {
    from: Date,
    /// Positive.
    #[schema(value_type = String)]
    amount: Amount,
    /// The price a payment for the due date `from` changed it to: expected
    /// from the next due date on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    paid: bool,
}

impl From<Expected> for RecurringAmount {
    fn from(e: Expected) -> Self {
        Self {
            from: e.from,
            amount: e.amount,
            paid: e.paid,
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
    /// What's expected, oldest first. A payment at a new price adds one.
    amounts: Vec<RecurringAmount>,
    /// When it's due, from `first_due` on: an iCalendar recurrence rule, such
    /// as `FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR`. A day a month doesn't have is
    /// its last.
    rule: String,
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
    /// An iCalendar recurrence rule: `FREQ` (daily to yearly), with
    /// `INTERVAL`, `BYMONTH`, `BYMONTHDAY`, `BYDAY`, `BYSETPOS`...
    rule: String,
    first_due: Date,
    ends: Option<Date>,
    counterparty_id: Option<Uuid>,
    category_id: Option<Uuid>,
    purpose_id: Option<Uuid>,
    /// Also match the past transactions that paid it: those like it, for the
    /// same other side and a similar amount, one for each due date.
    #[serde(default)]
    pub(crate) match_past: bool,
}

/// Fields left out stay as they are.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecurringEdit {
    name: Option<String>,
    /// All of them, in place of those it has.
    amounts: Option<Vec<RecurringAmount>>,
    rule: Option<String>,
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
    rule: String,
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

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DatesParams {
    /// An iCalendar recurrence rule.
    rule: String,
    first_due: Date,
}

/// When something would be due.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringDates {
    /// The first few.
    dates: Vec<Date>,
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
    let rule = r.rule.parse().map_err(|_| Problem::internal())?;
    Ok(Schedule::new(r.first_due, rule, r.ends))
}

impl Tracked {
    /// `f` of what's expected of it.
    fn expectation<T>(&self, f: impl FnOnce(Expectation<'_>) -> T) -> Result<T, Problem> {
        let payments: Vec<rules::Payment> = self
            .payments
            .iter()
            .map(|p| rules::Payment {
                date: p.date,
                amount: Amount::from_decimal(p.amount),
            })
            .collect();
        let r = &self.row;
        let amounts: Vec<Expected> = r
            .amounts
            .iter()
            .zip(&r.amounts_from)
            .zip(&r.amounts_paid)
            .map(|((amount, from), paid)| Expected {
                from: *from,
                amount: Amount::from_decimal(*amount),
                paid: *paid,
            })
            .collect();
        Ok(f(Expectation {
            schedule: &schedule(r)?,
            amounts: &amounts,
            counted: r.counted,
            payments: &payments,
            known_to: self.known_to,
        }))
    }

    /// Every due date through `through`.
    fn worked_out(&self, today: Date, through: Date) -> Result<Vec<rules::Due>, Problem> {
        self.expectation(|e| e.dues(today, through))
    }

    /// As the API shows it.
    fn item(&self) -> Result<Recurring, Problem> {
        let r = &self.row;
        let amounts = self.expectation(|e| e.amounts())?;
        Ok(Recurring {
            id: r.id,
            name: r.name.clone(),
            kind: RecurringKind::parse(&r.kind)?,
            commodity_id: r.commodity_id,
            amounts: amounts.into_iter().map(Into::into).collect(),
            rule: r.rule.clone(),
            first_due: r.first_due,
            ends: r.ends,
            counterparty_id: r.counterparty_id,
            category_id: r.category_id,
            purpose_id: r.purpose_id,
            version: r.version,
        })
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
            item: self.item()?,
        })
    }
}

/// One, with what paid it.
async fn tracked_one(db: &mut PgConnection, id: Uuid) -> Result<Option<Tracked>, Problem> {
    Ok(tracked(db, Some(&[id])).await?.pop())
}

/// When everything recurring is due and what paid it, as suggesters see it.
pub(crate) async fn due_dates(db: &mut PgConnection) -> Result<Vec<suggest::Recurring>, Problem> {
    let today = OffsetDateTime::now_utc().date();
    tracked(db, None)
        .await?
        .iter()
        .map(|t| {
            // Past the next one, to tell how near it is.
            let through = today + Duration::days(2 * schedule(&t.row)?.days());
            let dues = t.worked_out(today, through)?;
            Ok(suggest::Recurring {
                id: t.row.id,
                income: t.row.kind == RecurringKind::Income.as_str(),
                commodity: t.row.commodity_id,
                dues: dues
                    .into_iter()
                    .map(|d| suggest::DueDate {
                        date: d.date,
                        expected: d.expected.as_decimal(),
                        paid_by: d.payment.map(|p| t.payments[p].transaction_id),
                    })
                    .collect(),
            })
        })
        .collect()
}

/// How many past transactions are looked at for what paid one.
const ALIKE: usize = 100;

/// Of `loose`, those of transactions local AI finds most like `row`, and
/// `seed`, by date; none but `seed` without local AI.
async fn alike(
    model: Option<Arc<dyn Suggester>>,
    row: Row,
    loose: Vec<LooseRow>,
    seed: Option<(Uuid, i16)>,
) -> Result<Vec<LooseRow>, Problem> {
    let ids: HashSet<Uuid> = match model {
        Some(model) => tokio::task::spawn_blocking(move || model.similar(&row, ALIKE))
            .await
            .map_err(|_| Problem::internal())?
            .into_iter()
            .collect(),
        None => HashSet::new(),
    };
    Ok(loose
        .into_iter()
        .filter(|l| ids.contains(&l.transaction_id) || seed == Some((l.transaction_id, l.position)))
        .collect())
}

/// Its row, as suggesters see one, if it paid `amount` now to `side`.
fn as_row(
    kind: &str,
    account: Option<Uuid>,
    date: Date,
    amount: Decimal,
    description: &str,
    side: Value,
) -> Row {
    let mut facts = Facts::default();
    if side != Value::None {
        facts.set(Label::Counterparty, side);
    }
    Row {
        account,
        date,
        amount: if kind == RecurringKind::Income.as_str() {
            amount
        } else {
            -amount
        },
        description: description.to_owned(),
        bank: None,
        raw: serde_json::Value::Null,
        facts,
        transfer_candidates: Vec::new(),
        due: Vec::new(),
        duplicates: None,
    }
}

fn side(l: &LooseRow) -> Value {
    l.other_account_id
        .map_or_else(|| l.counterparty_id.into(), Value::Account)
}

fn payments_of(loose: &[LooseRow]) -> Vec<rules::Payment> {
    let of = |l: &LooseRow| rules::Payment {
        date: l.date,
        amount: Amount::from_decimal(l.amount),
    };
    loose.iter().map(of).collect()
}

/// Matches the past transactions that paid one, and records each. `model`:
/// local AI, trained on them.
pub(crate) async fn match_past(
    db: &mut PgConnection,
    model: Option<Arc<dyn Suggester>>,
    principal: Principal,
    id: Uuid,
    today: Date,
) -> Result<(), Problem> {
    let Some(r) = store::recurring::list(&mut *db, Some(&[id])).await?.pop() else {
        return Ok(());
    };
    let Some(amount) = r.amounts.last().copied() else {
        return Ok(());
    };
    let other: Value = r.counterparty_id.into();
    let mut loose = store::recurring::loose(&mut *db).await?;
    loose.retain(|l| {
        l.kind == r.kind
            && l.commodity_id == r.commodity_id
            && (other == Value::None || side(l) == other)
    });
    let row = as_row(&r.kind, None, today, amount, &r.name, other);
    let loose = alike(model, row, loose, None).await?;
    let schedule = schedule(&r)?;
    let through = today + Duration::days(schedule.days() / 2);
    let paid = rules::follow(
        &schedule,
        Amount::from_decimal(amount),
        &payments_of(&loose),
        through,
    );
    for l in paid.into_iter().map(|i| &loose[i]) {
        set_recurring(db, principal, l.transaction_id, |position, was| {
            if position == l.position {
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
    let Some(found) = tracked_one(db, id).await? else {
        return Ok(None);
    };
    let item = found.item()?;
    Snapshot::of(&item, item.version).map(Some)
}

/// The same, as if nothing had paid it: payments at new prices add amounts,
/// which aren't changes to it.
pub(crate) async fn unpaid(db: &mut PgConnection, id: Uuid) -> Result<Option<Snapshot>, Problem> {
    let Some(mut found) = tracked_one(db, id).await? else {
        return Ok(None);
    };
    found.payments.clear();
    let item = found.item()?;
    Snapshot::of(&item, item.version).map(Some)
}

/// Checks one and writes it.
async fn write(db: &mut PgConnection, r: &RecurringRow) -> Result<Recurring, Problem> {
    if r.first_due.year() < FIRST_YEAR {
        return Err(Problem::invalid(format!(
            "first_due: {FIRST_YEAR} or later"
        )));
    }
    if r.ends.is_some_and(|e| e < r.first_due) {
        return Err(Problem::invalid("ends: before first_due"));
    }
    r.rule
        .parse::<Rule>()
        .and_then(|rule| rule.check(r.first_due))
        .map_err(|e| Problem::invalid(format!("rule: {e}")))?;
    let commodity = store::commodities::get_many(&mut *db, &[r.commodity_id])
        .await?
        .pop()
        .ok_or_else(|| Problem::invalid("commodity_id: no such commodity"))?;
    let precision = u32::try_from(commodity.precision).unwrap_or(0);
    let mut r = r.clone();
    for a in &mut r.amounts {
        let amount = Amount::from_decimal(*a);
        if !amount.is_positive() {
            return Err(Problem::invalid("amount: must be positive"));
        }
        if amount.significant_scale() > precision {
            return Err(Problem::invalid(format!(
                "amount: {} has at most {precision} decimals",
                commodity.code
            )));
        }
        a.rescale(precision);
    }
    store::recurring::upsert(&mut *db, &r).await.map_err(|e| {
        write_error(e, || {
            format!("a recurring named {:?} already exists", r.name)
        })
    })?;
    tracked_one(db, r.id)
        .await?
        .ok_or_else(Problem::internal)?
        .item()
}

/// A rule as it's kept: without what doesn't change it.
fn written(rule: &str) -> Result<String, Problem> {
    let rule: Rule = rule
        .parse()
        .map_err(|e| Problem::invalid(format!("rule: {e}")))?;
    Ok(rule.to_string())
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
        amounts: vec![req.amount.as_decimal()],
        amounts_from: vec![if req.match_past { today } else { req.first_due }],
        amounts_paid: vec![false],
        counted: None,
        rule: written(&req.rule)?,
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
) -> Result<Recurring, Problem> {
    let mut row = locked(db, id, version).await?;
    let found = tracked_one(db, id).await?.ok_or_else(Problem::internal)?;
    let before = found.item()?;
    if let Some(n) = &req.name {
        valid_name(n)?.clone_into(&mut row.name);
    }
    if let Some(mut amounts) = req.amounts {
        if amounts.is_empty() {
            return Err(Problem::invalid("amounts: at least one"));
        }
        amounts.sort_by_key(|a| (a.from, a.paid));
        if amounts
            .windows(2)
            .any(|w| (w[0].from, w[0].paid) == (w[1].from, w[1].paid))
        {
            return Err(Problem::invalid("amounts: two from the same day"));
        }
        row.amounts = amounts.iter().map(|a| a.amount.as_decimal()).collect();
        row.amounts_from = amounts.iter().map(|a| a.from).collect();
        row.amounts_paid = amounts.iter().map(|a| a.paid).collect();
        row.counted = found.expectation(|e| e.last_paid())?;
    }
    if let Some(rule) = &req.rule {
        row.rule = written(rule)?;
    }
    row.first_due = req.first_due.unwrap_or(row.first_due);
    row.ends = req.ends.unwrap_or(row.ends);
    row.counterparty_id = req.counterparty_id.unwrap_or(row.counterparty_id);
    row.category_id = req.category_id.unwrap_or(row.category_id);
    row.purpose_id = req.purpose_id.unwrap_or(row.purpose_id);
    let after = write(db, &row).await?;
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
    locked(db, id, version).await?;
    let found = tracked_one(db, id).await?.ok_or_else(Problem::internal)?;
    let before = found.item()?;
    for p in found.payments {
        set_recurring(db, principal, p.transaction_id, |_, was| {
            was.filter(|r| *r != id)
        })
        .await?;
    }
    store::recurring::delete(&mut *db, id)
        .await
        .map_err(delete_error)?;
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
    let mut loose = store::recurring::loose(&mut *db).await?;
    let is_seed = |l: &LooseRow| l.transaction_id == p.transaction_id && l.position == p.split;
    let seed = loose.iter().find(|l| is_seed(l)).cloned().ok_or_else(|| {
        Problem::conflict("it isn't an income or expense, or already pays something recurring")
    })?;
    loose.retain(|l| {
        l.kind == seed.kind && l.commodity_id == seed.commodity_id && side(l) == side(&seed)
    });
    let row = as_row(
        &seed.kind,
        Some(seed.account_id),
        seed.date,
        seed.amount,
        &seed.description,
        side(&seed),
    );
    let key = (seed.transaction_id, seed.position);
    let model = state.suggestions.trained(&mut db).await?;
    let loose = alike(model, row, loose, Some(key)).await?;
    let at = loose
        .iter()
        .position(is_seed)
        .ok_or_else(Problem::internal)?;
    let found = rules::pattern(at, &payments_of(&loose));
    let last = &loose[found.payments.last().copied().unwrap_or(at)];
    let names = store::history::catalog(&mut db).await?.counterparties;
    let named = |id: Uuid| names.iter().find(|n| n.0 == id).map(|n| n.1.clone());
    let account = match last.other_account_id {
        Some(a) => store::accounts::get(&mut *db, a, false)
            .await?
            .map(|a| a.name),
        None => None,
    };
    Ok(axum::Json(RecurringDraft {
        name: account
            .or_else(|| last.counterparty_id.and_then(named))
            .unwrap_or_else(|| last.description.chars().take(100).collect()),
        kind: RecurringKind::parse(&last.kind)?,
        commodity_id: last.commodity_id,
        amount: Amount::from_decimal(last.amount),
        rule: found.rule.to_string(),
        first_due: found.first,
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

/// How many dates tell what a rule means.
const SHOWN_DATES: usize = 6;

/// When something would be due, by its rule.
#[utoipa::path(get, path = "/recurring/dates", tag = "recurring", security(("bearer" = [])),
    params(DatesParams),
    responses((status = OK, body = RecurringDates),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn dates(Query(p): Query<DatesParams>) -> Result<axum::Json<RecurringDates>, Problem> {
    let bad = |e| Problem::invalid(format!("rule: {e}"));
    let rule: Rule = p.rule.parse().map_err(bad)?;
    rule.check(p.first_due).map_err(bad)?;
    Ok(axum::Json(RecurringDates {
        dates: rule.dates(p.first_due).take(SHOWN_DATES).collect(),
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
        let model = state.suggestions.trained(&mut tx).await?;
        match_past(&mut tx, model, principal, id, state.today()).await?;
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
    let after = update_in(&mut tx, principal, id, version, req).await?;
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
