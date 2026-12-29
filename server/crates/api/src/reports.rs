//! `/api/v1/reports`: named reports built on the query engine
//! and the settlement. Others (income vs. expense, spending by category or
//! tag, balance history) are single `/query` calls.

use std::collections::{BTreeMap, HashMap};

use axum::extract::State;
use ledger::query::Bucket;
use ledger::{Amount, CommodityId, Month};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use time::Date;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::filter::{IdOrNone, TransactionFilter};
use crate::prices::ValuationOut;
use crate::problem::{Path, Problem, Query};
use crate::query::{BucketName, GroupBy, KindName, Measure, QueryRequest, run};
use crate::recurring::{RecurringDue, RecurringKind, tracked};
use crate::settlements::{compute, household, money};
use crate::valuation_prices::Need;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(balances))
        .routes(routes!(household_pool))
        .routes(routes!(recurring))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BalancesParams {
    /// Balances at the end of this day.
    date: Date,
    /// A commodity code (`USD`): each balance's value in it, too.
    value_in: Option<String>,
    /// The day whose prices value them. Default: `date`.
    price_date: Option<Date>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AccountBalance {
    account_id: Uuid,
    commodity_id: Uuid,
    /// At the commodity's precision.
    #[schema(value_type = String)]
    balance: Amount,
    /// With `value_in`: the balance's value in it, at its precision.
    /// Absent when no price connects them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    value: Option<Amount>,
    /// The price that valued it, for a balance in another commodity.
    #[serde(skip_serializing_if = "Option::is_none")]
    valuation: Option<ValuationOut>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Balances {
    date: Date,
    /// The commodity values are in, when asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    value_in_id: Option<Uuid>,
    /// Every account and commodity whose balance on the date isn't zero.
    balances: Vec<AccountBalance>,
    /// Missing or stale prices are being fetched: once `GET /prices/fetching`
    /// says they're done, the figures may be fresher.
    fetching: bool,
}

/// Each account's balance in each commodity at the end of a day, and with
/// `value_in`, its value at stored prices (missing ones fetched after it answers).
#[utoipa::path(get, path = "/reports/balances", tag = "reports", security(("bearer" = [])),
    params(BalancesParams),
    responses((status = OK, body = Balances),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn balances(
    State(state): State<AppState>,
    Query(p): Query<BalancesParams>,
) -> Result<axum::Json<Balances>, Problem> {
    let mut conn = state.pool.acquire().await?;
    let rows = run(
        &mut conn,
        &QueryRequest {
            measure: Measure::Balance,
            to: Some(p.date),
            group_by: vec![GroupBy::Account],
            ..QueryRequest::default()
        },
    )
    .await?;
    let mut balances: Vec<AccountBalance> = rows
        .into_iter()
        .map(|r| AccountBalance {
            account_id: r.account_id.unwrap_or_default(),
            commodity_id: r.commodity_id,
            balance: r.amount,
            value: None,
            valuation: None,
        })
        .collect();
    let mut value_in_id = None;
    let mut fetching = false;
    if let Some(code) = &p.value_in {
        let target = store::commodities::by_code(&mut *conn, code)
            .await?
            .ok_or_else(|| Problem::invalid(format!("no commodity {code}")))?;
        let scale = u32::try_from(target.precision).map_err(|_| Problem::internal())?;
        let date = p.price_date.unwrap_or(p.date);
        let needs: Vec<Need> = balances
            .iter()
            .map(|b| Need {
                from: b.commodity_id,
                to: target.id,
                date,
            })
            .collect();
        let loaded = state
            .pricing
            .load(&state.pool, &mut conn, state.today(), &needs)
            .await?;
        for b in &mut balances {
            if b.commodity_id == target.id {
                b.value = Some(b.balance);
                continue;
            }
            let Some(v) = loaded.prices.value(
                CommodityId::from_uuid(b.commodity_id),
                CommodityId::from_uuid(target.id),
                date,
            ) else {
                continue;
            };
            b.value = Some(
                v.rate
                    .convert(b.balance, scale)
                    .map_err(|_| Problem::internal())?,
            );
            b.valuation = Some(ValuationOut::new(&v, &loaded.rows));
        }
        value_in_id = Some(target.id);
        fetching = loaded.fetching;
    }
    Ok(axum::Json(Balances {
        date: p.date,
        value_in_id,
        balances,
        fetching,
    }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryAmount {
    category_id: Option<Uuid>,
    #[schema(value_type = String)]
    amount: Amount,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PartyAmount {
    party_id: Uuid,
    #[schema(value_type = String)]
    amount: Amount,
}

/// The household's month, in USD. Income, expenses and
/// savings count only amounts in USD; stipends and business
/// funding come from the settlement, which values other commodities at
/// prices.
#[derive(Debug, Serialize, ToSchema)]
pub struct HouseholdPool {
    #[schema(value_type = String, example = "2026-06")]
    month: Month,
    currency_id: Uuid,
    /// Income for the household, by category (positive). Money out of an
    /// investment into a liquid account counts.
    income: Vec<CategoryAmount>,
    /// Spending for the household, by category (negative). Money into an
    /// investment or a loan (a mortgage's principal) counts.
    expenses: Vec<CategoryAmount>,
    /// What the household owes each person for the month.
    stipends: Vec<PartyAmount>,
    /// How much each business's net funding grew this month.
    business_funding: Vec<PartyAmount>,
    /// The change in the household's own liquid accounts over the month.
    #[schema(value_type = String)]
    shared_savings_change: Amount,
    /// What `income` and `expenses` were computed from: with `kind` and a
    /// `category_id` added, the transactions behind one figure.
    filter: TransactionFilter,
    /// The transactions behind `shared_savings_change`; absent with no
    /// shared liquid accounts.
    #[serde(skip_serializing_if = "Option::is_none")]
    savings_filter: Option<TransactionFilter>,
    /// Missing or stale prices are being fetched: once `GET /prices/fetching`
    /// says they're done, the figures may be fresher.
    fetching: bool,
}

/// The household pool for one month: shared income and expenses, stipends,
/// business funding, and the change in shared savings.
#[utoipa::path(get, path = "/reports/household-pool/{month}", tag = "reports", security(("bearer" = [])),
    params(("month" = String, Path, description = "`YYYY-MM`")),
    responses((status = OK, body = HouseholdPool),
              (status = CONFLICT, description = "No USD commodity yet", body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn household_pool(
    State(state): State<AppState>,
    Path(month): Path<Month>,
) -> Result<axum::Json<HouseholdPool>, Problem> {
    let mut conn = state.pool.acquire().await?;
    let db = &mut *conn;
    let (household_id, currency) = household(db).await?;
    let (household_id, currency) = (*household_id.as_uuid(), *currency.as_uuid());
    let (from, to) = (month.first_day(), month.last_day());
    let filter = TransactionFilter {
        from: Some(from),
        to: Some(to),
        purpose_id: vec![IdOrNone(Some(household_id))],
        commodity_id: vec![currency],
        ..TransactionFilter::default()
    };

    let mut income = Vec::new();
    let mut expenses = Vec::new();
    let rows = run(
        db,
        &QueryRequest {
            from: Some(from),
            to: Some(to),
            purpose_ids: vec![Some(household_id)],
            commodity_ids: vec![currency],
            kinds: vec![KindName::Income, KindName::Expense],
            group_by: vec![GroupBy::Kind, GroupBy::Category],
            ..QueryRequest::default()
        },
    )
    .await?;
    for r in rows {
        let line = CategoryAmount {
            category_id: r.category_id.flatten(),
            amount: r.amount,
        };
        match r.kind {
            Some(KindName::Income) => income.push(line),
            _ => expenses.push(line),
        }
    }

    let accounts = store::accounts::list(&mut *db, None, i64::MAX).await?;
    let shared: Vec<Uuid> = accounts
        .iter()
        .filter(|a| a.liquid && a.owner_id == household_id)
        .map(|a| a.id)
        .collect();
    let c = compute(&state.pool, db, &state.pricing, state.today(), month).await?;
    let m = |a: Amount| money(a, c.scale);
    let balance = async |db: &mut PgConnection, day: Date| -> Result<Amount, Problem> {
        if shared.is_empty() {
            return Ok(Amount::ZERO);
        }
        let rows = run(
            db,
            &QueryRequest {
                measure: Measure::Balance,
                to: Some(day),
                account_ids: shared.clone(),
                commodity_ids: vec![currency],
                ..QueryRequest::default()
            },
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| r.amount)
            .next()
            .unwrap_or_default())
    };
    let savings_filter = (!shared.is_empty()).then(|| TransactionFilter {
        from: Some(from),
        to: Some(to),
        account_id: shared.clone(),
        commodity_id: vec![currency],
        ..TransactionFilter::default()
    });
    let end = balance(db, month.last_day()).await?;
    let start = balance(db, month.previous().last_day()).await?;
    let shared_savings_change = m(end.checked_sub(start).map_err(|_| Problem::internal())?);

    let now = c
        .settlement
        .statement(month)
        .map_err(|_| Problem::internal())?;
    let before = c
        .settlement
        .statement(month.previous())
        .map_err(|_| Problem::internal())?;
    let prior: BTreeMap<Uuid, Amount> = before
        .parties
        .iter()
        .map(|e| (*e.party.as_uuid(), e.outstanding))
        .collect();
    let kinds: BTreeMap<Uuid, String> = store::parties::all(&mut *db)
        .await?
        .into_iter()
        .map(|p| (p.id, p.kind))
        .collect();
    let mut stipends = Vec::new();
    let mut business_funding = Vec::new();
    for e in &now.parties {
        let id = *e.party.as_uuid();
        match kinds.get(&id).map(String::as_str) {
            Some("person") => stipends.push(PartyAmount {
                party_id: id,
                amount: m(e.stipend),
            }),
            Some("business") => {
                let was = prior.get(&id).copied().unwrap_or_default();
                let grew = e
                    .outstanding
                    .checked_sub(was)
                    .map_err(|_| Problem::internal())?;
                business_funding.push(PartyAmount {
                    party_id: id,
                    amount: m(grew),
                });
            }
            _ => {}
        }
    }

    Ok(axum::Json(HouseholdPool {
        month,
        currency_id: currency,
        income,
        expenses,
        stipends,
        business_funding,
        shared_savings_change,
        filter,
        savings_filter,
        fetching: c.fetching,
    }))
}

/// The most years one recurring report covers.
const RECURRING_YEARS: i64 = 5;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RecurringParams {
    /// First day.
    from: Date,
    /// Last day, at most 5 years later. It can be in the future.
    to: Date,
    /// Default: `month`.
    bucket: Option<BucketName>,
}

/// One period's income or expenses, in one commodity. All positive.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringPeriod {
    /// Its first day.
    start: Date,
    commodity_id: Uuid,
    kind: RecurringKind,
    /// The due dates that count in it, added up.
    #[schema(value_type = String)]
    expected: Amount,
    /// What was paid or received for something recurring.
    #[schema(value_type = String)]
    recurring: Amount,
    /// Every other income or expense.
    #[schema(value_type = String)]
    other: Amount,
}

/// A due date in the report.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringReportDue {
    recurring_id: Uuid,
    /// The first day of the period it counts in: its payment's, or if it
    /// isn't paid, its own.
    start: Date,
    #[serde(flatten)]
    due: RecurringDue,
}

/// What was expected and what was paid, period by period.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringReport {
    /// By start; those with nothing are left out.
    periods: Vec<RecurringPeriod>,
    /// By date.
    dues: Vec<RecurringReportDue>,
}

/// Recurring income and expenses by period, next to all the other: what was
/// expected and paid, and for periods to come, what's expected.
#[utoipa::path(get, path = "/reports/recurring", tag = "reports", security(("bearer" = [])),
    params(RecurringParams),
    responses((status = OK, body = RecurringReport),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn recurring(
    State(state): State<AppState>,
    Query(p): Query<RecurringParams>,
) -> Result<axum::Json<RecurringReport>, Problem> {
    if p.to < p.from || (p.to - p.from).whole_days() > RECURRING_YEARS * 366 {
        return Err(Problem::invalid(format!(
            "to: from `from` to {RECURRING_YEARS} years later"
        )));
    }
    let bucket = p.bucket.unwrap_or(BucketName::Month);
    let mut db = state.pool.acquire().await?;
    let rows = run(
        &mut db,
        &QueryRequest {
            from: Some(p.from),
            to: Some(p.to),
            kinds: vec![KindName::Expense, KindName::Income],
            group_by: vec![GroupBy::Kind, GroupBy::Recurring],
            bucket: Some(bucket),
            ..QueryRequest::default()
        },
    )
    .await?;
    let sum = |a: Amount, b: Amount| a.checked_add(b).map_err(|_| Problem::internal());
    // Expected, recurring, other.
    let mut periods: BTreeMap<(Date, Uuid, bool), [Amount; 3]> = BTreeMap::new();
    for r in rows {
        let start = r.bucket.ok_or_else(Problem::internal)?;
        let income = r.kind == Some(KindName::Income);
        let sums = periods.entry((start, r.commodity_id, income)).or_default();
        let which = if r.recurring_id.flatten().is_some() {
            1
        } else {
            2
        };
        let amount = if income { r.amount } else { -r.amount };
        sums[which] = sum(sums[which], amount)?;
    }
    let mut dues = Vec::new();
    for t in tracked(&mut db, None).await? {
        let income = RecurringKind::parse(&t.row.kind)? == RecurringKind::Income;
        for due in t.dues(state.today(), p.to)? {
            let counts = due.payment.as_ref().map_or(due.date, |p| p.date);
            if counts < p.from || counts > p.to {
                continue;
            }
            let start = Bucket::from(bucket).start(counts);
            let sums = periods
                .entry((start, t.row.commodity_id, income))
                .or_default();
            sums[0] = sum(sums[0], due.expected)?;
            dues.push(RecurringReportDue {
                recurring_id: t.row.id,
                start,
                due,
            });
        }
    }
    dues.sort_by_key(|d| (d.due.date, d.recurring_id));
    let commodities: Vec<Uuid> = periods.keys().map(|k| k.1).collect();
    let scale: HashMap<Uuid, u32> = store::commodities::get_many(&mut *db, &commodities)
        .await?
        .into_iter()
        .map(|c| (c.id, u32::try_from(c.precision).unwrap_or(0)))
        .collect();
    let periods = periods
        .into_iter()
        .map(|((start, commodity_id, income), sums)| {
            let scale = *scale.get(&commodity_id).ok_or_else(Problem::internal)?;
            let [expected, recurring, other] = sums.map(|a| money(a, scale));
            Ok(RecurringPeriod {
                start,
                commodity_id,
                kind: if income {
                    RecurringKind::Income
                } else {
                    RecurringKind::Expense
                },
                expected,
                recurring,
                other,
            })
        })
        .collect::<Result<_, Problem>>()?;
    Ok(axum::Json(RecurringReport { periods, dues }))
}
