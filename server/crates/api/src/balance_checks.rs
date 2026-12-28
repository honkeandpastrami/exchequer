//! `/api/v1/balance-checks`: the balance the bank shows for
//! an account on a date, compared with the ledger every time it's read. A
//! check is resolved when the ledger matches on the day, or when postings
//! near the day account for the difference ([`ledger::resolution`]); a
//! resolved check marks the account verified through its date. An open one
//! comes with candidate explanations from the deterministic discrepancy
//! finder, searched since the last verified date.
//!
//! Amounts are as the bank shows them: for credit cards and mortgages the
//! amount owed is positive. They're stored in the ledger's sign.

use std::collections::HashMap;

use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use ledger::discrepancy::{self, Entry, Reason};
use ledger::resolution::{self, Resolution};
use ledger::settlement::SplitRef;
use ledger::{Amount, TransactionId};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use store::audit::Action;
use store::balance_checks::CheckRow;
use time::{Date, Duration, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::auth::Principal;
use crate::common::{Snapshot, audit};
use crate::conventions::{IfMatch, Page, etag};
use crate::problem::{Json, Path, Problem, Query};
use crate::transactions::{Leg, NewTransaction, batch_for, book, delete_one};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, delete))
        .routes(routes!(reconcile, unreconcile))
}

/// A check's own fields never change (its status is computed on read); its
/// ETag is fixed.
const VERSION: i64 = 1;

// ------------------------------------------------------------- Schemas ----

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewBalanceCheck {
    account_id: Uuid,
    /// Default: USD.
    commodity_id: Option<Uuid>,
    /// Default: today in the server's time zone.
    date: Option<Date>,
    /// As the bank shows it (owed amounts positive on cards and mortgages).
    #[schema(value_type = String, example = "1234.56")]
    amount: Amount,
}

/// The difference the user saw, so a ledger that moved since isn't
/// adjusted blindly.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Reconcile {
    /// The check's `difference` as last read.
    #[schema(value_type = String, example = "0.03")]
    difference: Amount,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidateReason {
    /// Two postings of the same amount a few days apart, one equal to the
    /// difference.
    DuplicatePair,
    /// One posting equal to the difference: recorded twice, or not in the
    /// bank yet.
    EqualsDifference,
    /// Dated around the check date; the bank may count it on the other side.
    DateBoundary,
    /// Recorded with the wrong sign (the difference is twice its amount).
    SignFlipped,
    /// Two or three postings that together equal the difference.
    Subset,
    /// Two adjacent digits swapped in one posting.
    Transposition,
    /// The difference is a multiple of 9 in the smallest unit, typical of a
    /// transposition typo.
    MultipleOfNine,
}

impl From<Reason> for CandidateReason {
    fn from(r: Reason) -> Self {
        match r {
            Reason::DuplicatePair => Self::DuplicatePair,
            Reason::EqualsDifference => Self::EqualsDifference,
            Reason::DateBoundary => Self::DateBoundary,
            Reason::SignFlipped => Self::SignFlipped,
            Reason::Subset => Self::Subset,
            Reason::Transposition => Self::Transposition,
            Reason::MultipleOfNine => Self::MultipleOfNine,
        }
    }
}

/// Where a check stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// The ledger equals the bank's figure on the day.
    Matches,
    /// Postings near the day, counted on the other side of it by the bank,
    /// account for the difference (`shifted`).
    Resolved,
    /// Several different sets of postings near the day account for it.
    Ambiguous,
    /// Nothing accounts for it yet.
    Open,
    /// Nothing simple accounts for it and too many postings are near the day
    /// to search.
    TooBusy,
}

impl CheckStatus {
    fn verified(self) -> bool {
        matches!(self, Self::Matches | Self::Resolved)
    }
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct Window {
    from: Date,
    to: Date,
    postings: usize,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CandidateSplit {
    transaction_id: Uuid,
    position: usize,
}

/// A possible explanation for the difference, most likely first.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Candidate {
    reason: CandidateReason,
    splits: Vec<CandidateSplit>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BalanceCheck {
    id: Uuid,
    account_id: Uuid,
    commodity_id: Uuid,
    date: Date,
    /// What the bank showed.
    #[schema(value_type = String)]
    amount: Amount,
    /// `user` or `ofx`.
    source: String,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    /// The ledger's balance at the end of `date`, signed like `amount`.
    #[schema(value_type = String)]
    ledger: Amount,
    /// `ledger − amount`.
    #[schema(value_type = String)]
    difference: Amount,
    status: CheckStatus,
    /// The days searched for postings the bank counted on the other side of
    /// `date`, and how many postings they hold.
    window: Window,
    /// For a resolved check: the postings the bank counted on the other side
    /// of `date` (dated up to it but not counted, or after it but counted).
    #[serde(skip_serializing_if = "Option::is_none")]
    shifted: Option<Vec<CandidateSplit>>,
    /// The adjustments with *Reconciliation* on this account, commodity and
    /// day.
    reconciled: Vec<CandidateSplit>,
    /// The latest date up to this check's on which a check of the same
    /// account and commodity was resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    verified_through: Option<Date>,
    /// For a check not resolved: candidates were searched after this date
    /// (the last verified date before the check), or from the beginning if
    /// absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    searched_after: Option<Date>,
    /// For a check not resolved, on a single check only.
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<Vec<Candidate>>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListParams {
    account_id: Option<Uuid>,
    commodity_id: Option<Uuid>,
    /// Only checks that aren't resolved.
    open: Option<bool>,
    /// Items per page (default 100, max 500).
    limit: Option<u32>,
    /// `next_cursor` from the previous page. Opaque.
    cursor: Option<String>,
}

// ------------------------------------------------------------- Helpers ----

/// Banks show what's owed on these as positive.
pub(crate) fn owed_positive(kind: &str) -> bool {
    matches!(kind, "credit_card" | "mortgage")
}

pub(crate) fn shown(a: Amount, owed: bool) -> Amount {
    if owed { -a } else { a }
}

pub(crate) fn scaled(a: Amount, scale: u32) -> Amount {
    let mut d = a.as_decimal();
    if d.is_zero() {
        d = rust_decimal::Decimal::ZERO;
    }
    d.rescale(scale);
    Amount::from_decimal(d)
}

pub(crate) async fn account_kind(db: &mut PgConnection, id: Uuid) -> Result<String, Problem> {
    Ok(store::accounts::get(&mut *db, id, false)
        .await?
        .ok_or_else(Problem::internal)?
        .kind)
}

async fn scale_of(db: &mut PgConnection, commodity: Uuid) -> Result<u32, Problem> {
    let c = store::commodities::get(&mut *db, commodity, false)
        .await?
        .ok_or_else(Problem::internal)?;
    u32::try_from(c.precision).map_err(|_| Problem::internal())
}

/// One check's status, and the postings it found shifted.
#[derive(Debug, Clone)]
struct Standing {
    id: Uuid,
    date: Date,
    status: CheckStatus,
    window: Window,
    shifted: Vec<SplitRef>,
    reconciled: Vec<SplitRef>,
}

/// Every check of the account and commodity, oldest first, with its status:
/// one query for the checks, one for the postings around all of them.
async fn history(
    db: &mut PgConnection,
    account: Uuid,
    commodity: Uuid,
) -> Result<Vec<Standing>, Problem> {
    let mut checks = store::balance_checks::list(
        &mut *db,
        None,
        Some(account),
        Some(commodity),
        None,
        i64::MAX,
    )
    .await?;
    checks.reverse();
    let (Some(first), Some(last)) = (checks.first(), checks.last()) else {
        return Ok(Vec::new());
    };
    let near = Duration::days(discrepancy::NEAR_DAYS);
    let entries = entries(
        store::balance_checks::postings(
            &mut *db,
            account,
            commodity,
            Some(first.date - near - Duration::days(1)),
            last.date + near,
        )
        .await?,
    )?;
    let reconciliations = store::balance_checks::reconciliations(
        &mut *db,
        account,
        commodity,
        first.date - near,
        last.date + near,
    )
    .await?;
    // An adjustment is the user's, never one the bank counted on another day.
    let entries: Vec<Entry> = entries
        .into_iter()
        .filter(|e| {
            !reconciliations.iter().any(|r| {
                r.0 == *e.source.transaction.as_uuid()
                    && usize::try_from(r.1).is_ok_and(|p| p == e.source.position)
            })
        })
        .collect();
    let scale = scale_of(db, commodity).await?;
    checks
        .iter()
        .map(|c| {
            let window: Vec<Entry> = entries
                .iter()
                .filter(|e| (e.date - c.date).abs() <= near)
                .cloned()
                .collect();
            let r = resolution::resolve(
                Amount::from_decimal(c.ledger),
                Amount::from_decimal(c.balance),
                c.date,
                &window,
                scale,
            );
            let (status, shifted) = match r {
                Resolution::Matches => (CheckStatus::Matches, Vec::new()),
                Resolution::Resolved { shifted } => (CheckStatus::Resolved, shifted),
                Resolution::Ambiguous => (CheckStatus::Ambiguous, Vec::new()),
                Resolution::Open => (CheckStatus::Open, Vec::new()),
                Resolution::TooBusy => (CheckStatus::TooBusy, Vec::new()),
            };
            Ok(Standing {
                id: c.id,
                date: c.date,
                status,
                window: Window {
                    from: c.date - near,
                    to: c.date + near,
                    postings: window.len(),
                },
                shifted,
                reconciled: reconciliations
                    .iter()
                    .filter(|r| r.2 == c.date)
                    .map(|r| {
                        Ok(SplitRef {
                            transaction: TransactionId::from_uuid(r.0),
                            position: usize::try_from(r.1).map_err(|_| Problem::internal())?,
                        })
                    })
                    .collect::<Result<_, Problem>>()?,
            })
        })
        .collect()
}

fn entries(rows: Vec<(Uuid, i16, Date, rust_decimal::Decimal)>) -> Result<Vec<Entry>, Problem> {
    rows.into_iter()
        .map(|(t, p, date, q)| {
            Ok(Entry {
                source: SplitRef {
                    transaction: TransactionId::from_uuid(t),
                    position: usize::try_from(p).map_err(|_| Problem::internal())?,
                },
                date,
                quantity: Amount::from_decimal(q),
            })
        })
        .collect()
}

fn split(s: SplitRef) -> CandidateSplit {
    CandidateSplit {
        transaction_id: *s.transaction.as_uuid(),
        position: s.position,
    }
}

/// The API form of a stored check, given its account's `history`, with
/// candidates if asked for.
async fn output(
    db: &mut PgConnection,
    row: CheckRow,
    history: &[Standing],
    with_candidates: bool,
) -> Result<BalanceCheck, Problem> {
    let owed = owed_positive(&account_kind(db, row.account_id).await?);
    let scale = scale_of(db, row.commodity_id).await?;
    let this = history
        .iter()
        .find(|s| s.id == row.id)
        .ok_or_else(Problem::internal)?;
    let verified_through = history
        .iter()
        .filter(|s| s.status.verified() && s.date <= row.date)
        .map(|s| s.date)
        .max();
    let searched_after = history
        .iter()
        .filter(|s| s.status.verified() && s.date < row.date)
        .map(|s| s.date)
        .max();
    let difference = Amount::from_decimal(row.ledger)
        .checked_sub(Amount::from_decimal(row.balance))
        .map_err(|_| Problem::internal())?;

    let open = !this.status.verified();
    let candidates = if with_candidates && open {
        let until = row.date + Duration::days(discrepancy::NEAR_DAYS);
        let entries = entries(
            store::balance_checks::postings(
                &mut *db,
                row.account_id,
                row.commodity_id,
                searched_after,
                until,
            )
            .await?,
        )?;
        Some(
            discrepancy::candidates(&entries, row.date, difference, scale)
                .into_iter()
                .map(|c| Candidate {
                    reason: c.reason.into(),
                    splits: c.sources.into_iter().map(split).collect(),
                })
                .collect(),
        )
    } else {
        None
    };

    Ok(BalanceCheck {
        id: row.id,
        account_id: row.account_id,
        commodity_id: row.commodity_id,
        date: row.date,
        amount: scaled(shown(Amount::from_decimal(row.balance), owed), scale),
        source: row.source,
        created_at: row.created_at,
        ledger: scaled(shown(Amount::from_decimal(row.ledger), owed), scale),
        difference: scaled(shown(difference, owed), scale),
        status: this.status,
        window: this.window,
        shifted: (this.status == CheckStatus::Resolved)
            .then(|| this.shifted.iter().copied().map(split).collect()),
        reconciled: this.reconciled.iter().copied().map(split).collect(),
        verified_through,
        searched_after: open.then_some(searched_after).flatten(),
        candidates,
    })
}

/// The days of the account's resolved checks in the commodity.
pub(crate) async fn resolved_days(
    db: &mut PgConnection,
    account: Uuid,
    commodity: Uuid,
) -> Result<Vec<Date>, Problem> {
    Ok(history(db, account, commodity)
        .await?
        .into_iter()
        .filter(|s| s.status.verified())
        .map(|s| s.date)
        .collect())
}

/// Books an adjustment with *Reconciliation* for the check's `difference`,
/// on its day. Refused if the difference is another, or if a later check is
/// resolved.
async fn settle(
    db: &mut PgConnection,
    principal: Principal,
    row: &CheckRow,
    history: &[Standing],
    now: Amount,
    seen: Amount,
) -> Result<(), Problem> {
    if now != seen {
        return Err(Problem::conflict(format!("the difference is now {now}")));
    }
    if history
        .iter()
        .any(|s| s.date > row.date && s.status.verified())
    {
        return Err(Problem::conflict(
            "a later check of this account is resolved; reconciling would break it",
        ));
    }
    let reconciliation = store::counterparties::reconciliation(&mut *db)
        .await?
        .ok_or_else(Problem::internal)?;
    // What the ledger is missing, in its own sign.
    let missing = Amount::from_decimal(row.balance)
        .checked_sub(Amount::from_decimal(row.ledger))
        .map_err(|_| Problem::internal())?;
    let ours = Leg::new(Some(row.account_id), None, row.commodity_id, missing);
    let adjustment = NewTransaction::adjustment(row.date, "Reconciliation", ours, reconciliation);
    let batch = batch_for(&mut *db, principal, None).await?;
    book(db, principal, adjustment, batch).await?;
    Ok(())
}

async fn one(db: &mut PgConnection, id: Uuid) -> Result<CheckRow, Problem> {
    store::balance_checks::list(&mut *db, Some(id), None, None, None, 1)
        .await?
        .pop()
        .ok_or_else(Problem::not_found)
}

fn parse_cursor(c: &str) -> Result<(Date, Uuid), Problem> {
    let bad = || Problem::invalid("invalid cursor");
    let (d, id) = c.split_once('_').ok_or_else(bad)?;
    let format = time::macros::format_description!("[year]-[month]-[day]");
    Ok((
        Date::parse(d, &format).map_err(|_| bad())?,
        Uuid::try_parse(id).map_err(|_| bad())?,
    ))
}

// ------------------------------------------------------------ Handlers ----

/// List balance checks, newest first, each compared with the current ledger.
#[utoipa::path(get, path = "/balance-checks", tag = "balance-checks", security(("bearer" = [])),
    params(ListParams),
    responses((status = OK, body = Page<BalanceCheck>)))]
async fn list(
    State(state): State<AppState>,
    Query(p): Query<ListParams>,
) -> Result<axum::Json<Page<BalanceCheck>>, Problem> {
    let after = p.cursor.as_deref().map(parse_cursor).transpose()?;
    let limit = i64::from(p.limit.unwrap_or(100).clamp(1, 500));
    let only_open = p.open.unwrap_or(false);
    let mut conn = state.pool.acquire().await?;
    // Open checks are found by status, after the query: read them all.
    let rows = store::balance_checks::list(
        &mut *conn,
        None,
        p.account_id,
        p.commodity_id,
        after,
        if only_open { i64::MAX } else { limit + 1 },
    )
    .await?;
    let mut histories: HashMap<(Uuid, Uuid), Vec<Standing>> = HashMap::new();
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let key = (r.account_id, r.commodity_id);
        if let std::collections::hash_map::Entry::Vacant(e) = histories.entry(key) {
            e.insert(history(&mut conn, key.0, key.1).await?);
        }
        let h = histories.get(&key).ok_or_else(Problem::internal)?;
        let check = output(&mut conn, r, h, false).await?;
        if !only_open || !check.status.verified() {
            items.push(check);
        }
    }
    Ok(axum::Json(Page::from_rows(items, limit, |c| {
        format!("{}_{}", c.date, c.id)
    })))
}

/// One balance check, with candidate explanations if it isn't resolved.
#[utoipa::path(get, path = "/balance-checks/{id}", tag = "balance-checks", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = BalanceCheck, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn get(State(state): State<AppState>, Path(id): Path<Uuid>) -> Result<Response, Problem> {
    let mut conn = state.pool.acquire().await?;
    let row = one(&mut conn, id).await?;
    let h = history(&mut conn, row.account_id, row.commodity_id).await?;
    let check = output(&mut conn, row, &h, true).await?;
    Ok((StatusCode::OK, etag(VERSION), axum::Json(check)).into_response())
}

/// Record what the bank shows and compare it with the ledger. A check not
/// resolved comes with candidate explanations.
#[utoipa::path(post, path = "/balance-checks", tag = "balance-checks", security(("bearer" = [])),
    request_body = NewBalanceCheck,
    responses((status = CREATED, body = BalanceCheck, headers(("ETag" = String), ("Location" = String))),
              (status = CONFLICT, description = "No commodity given and no USD commodity", body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn create(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<NewBalanceCheck>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let id = Uuid::now_v7();
    let check = create_in(&mut tx, principal, id, req, state.today()).await?;
    tx.commit().await?;
    let mut res = (StatusCode::CREATED, etag(VERSION), axum::Json(check)).into_response();
    if let Ok(loc) = format!("/api/v1/balance-checks/{id}").parse() {
        res.headers_mut().insert(header::LOCATION, loc);
    }
    Ok(res)
}

/// Delete a balance check, and its reconciliation if it has one: the
/// adjustments stay only if another check of the same day is resolved with
/// them.
#[utoipa::path(delete, path = "/balance-checks/{id}", tag = "balance-checks", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Reconciled, and a later check is resolved, the month is closed, or its transaction has other splits", body = Problem, content_type = "application/problem+json"),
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

/// Records a check as `id`, with every check a `POST` makes.
pub(crate) async fn create_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    req: NewBalanceCheck,
    today: Date,
) -> Result<BalanceCheck, Problem> {
    let account = store::accounts::get(&mut *db, req.account_id, false)
        .await?
        .ok_or_else(|| Problem::invalid(format!("unknown account {}", req.account_id)))?;
    let commodity = match req.commodity_id {
        Some(c) => c,
        None => crate::settlements::currency(&mut *db)
            .await?
            .map(|c| *c.as_uuid())
            .ok_or_else(|| {
                Problem::conflict(format!(
                    "give commodity_id (the default, {}, doesn't exist yet)",
                    crate::settlements::CURRENCY
                ))
            })?,
    };
    let precision = store::commodities::get(&mut *db, commodity, false)
        .await?
        .ok_or_else(|| Problem::invalid(format!("unknown commodity {commodity}")))?
        .precision;
    if i64::from(req.amount.significant_scale()) > i64::from(precision) {
        return Err(Problem::invalid(format!(
            "amount has more than {precision} decimals"
        )));
    }
    let date = req.date.unwrap_or(today);
    let balance = shown(req.amount, owed_positive(&account.kind));
    store::balance_checks::insert(
        &mut *db,
        id,
        req.account_id,
        commodity,
        date,
        balance.as_decimal(),
        "user",
    )
    .await?;
    let row = one(&mut *db, id).await?;
    let h = history(&mut *db, row.account_id, row.commodity_id).await?;
    let check = output(&mut *db, row, &h, true).await?;
    let mut logged = check.clone();
    logged.candidates = None;
    audit(
        &mut *db,
        principal,
        Action::Create,
        "balance_check",
        id,
        None,
        Some(&logged),
    )
    .await?;
    Ok(check)
}

/// Deletes `id`, with every check a `DELETE` makes, and records it.
pub(crate) async fn delete_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
) -> Result<(), Problem> {
    if version != VERSION {
        return Err(Problem::stale());
    }
    if !store::balance_checks::lock(&mut *db, id).await? {
        return Err(Problem::not_found());
    }
    let row = one(&mut *db, id).await?;
    let h = history(&mut *db, row.account_id, row.commodity_id).await?;
    let before = output(&mut *db, row, &h, false).await?;
    let this = h
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(Problem::internal)?;
    let shared = h
        .iter()
        .any(|s| s.id != id && s.date == this.date && s.status.verified());
    if !shared {
        remove_reconciliation(&mut *db, principal, this, &h).await?;
    }
    store::balance_checks::delete(&mut *db, id).await?;
    audit(
        &mut *db,
        principal,
        Action::Delete,
        "balance_check",
        id,
        Some(&before),
        None,
    )
    .await?;
    Ok(())
}

/// Deletes the check's adjustments with *Reconciliation*, if any. Refused if
/// a later check is resolved, in a closed month, or if it would take other
/// splits along.
async fn remove_reconciliation(
    db: &mut PgConnection,
    principal: Principal,
    this: &Standing,
    history: &[Standing],
) -> Result<(), Problem> {
    if this.reconciled.is_empty() {
        return Ok(());
    }
    if history
        .iter()
        .any(|s| s.date > this.date && s.status.verified())
    {
        return Err(Problem::conflict(
            "a later check of this account is resolved; removing this reconciliation would break it",
        ));
    }
    let mut done: Vec<TransactionId> = Vec::new();
    for s in &this.reconciled {
        if done.contains(&s.transaction) {
            continue;
        }
        let id = *s.transaction.as_uuid();
        let splits = store::transactions::get(&mut *db, id, true)
            .await?
            .ok_or_else(Problem::internal)?
            .splits
            .len();
        let ours = this
            .reconciled
            .iter()
            .filter(|r| r.transaction == s.transaction)
            .count();
        if splits > ours {
            return Err(Problem::conflict(
                "this check's reconciliation is in a transaction with other splits; move it to one of its own first",
            ));
        }
        delete_one(&mut *db, principal, id).await?;
        done.push(s.transaction);
    }
    Ok(())
}

/// Refuses to put back a check deleted with its reconciliation where the
/// adjustment would break a check resolved without it.
pub(crate) async fn check_restorable(
    db: &mut PgConnection,
    deleted: &serde_json::Value,
) -> Result<(), Problem> {
    let deleted: Deleted =
        serde_json::from_value(deleted.clone()).map_err(|_| Problem::internal())?;
    let h = history(db, deleted.account_id, deleted.commodity_id).await?;
    if h.iter()
        .any(|s| s.date >= deleted.date && s.status.verified())
    {
        return Err(Problem::conflict(
            "a check of this account on that day or later is resolved; putting the reconciliation back would break it",
        ));
    }
    Ok(())
}

/// What `check_restorable` needs of a check as the audit log kept it.
#[derive(Deserialize)]
struct Deleted {
    account_id: Uuid,
    commodity_id: Uuid,
    date: Date,
}

/// Records a balance a bank file reported (`source`, e.g. `ofx`), signed as
/// the ledger signs it, and returns the check, with candidates if it isn't
/// resolved.
pub(crate) async fn record(
    db: &mut PgConnection,
    principal: Principal,
    account_id: Uuid,
    commodity_id: Uuid,
    date: Date,
    balance: Amount,
    source: &str,
) -> Result<BalanceCheck, Problem> {
    let id = Uuid::now_v7();
    store::balance_checks::insert(
        &mut *db,
        id,
        account_id,
        commodity_id,
        date,
        balance.as_decimal(),
        source,
    )
    .await?;
    let row = one(&mut *db, id).await?;
    let h = history(&mut *db, row.account_id, row.commodity_id).await?;
    let check = output(&mut *db, row, &h, true).await?;
    let mut logged = check.clone();
    logged.candidates = None;
    audit(
        db,
        principal,
        Action::Create,
        "balance_check",
        id,
        None,
        Some(&logged),
    )
    .await?;
    Ok(check)
}

/// Books an adjustment with *Reconciliation* on the check's day
/// so the ledger equals the bank's figure, and returns the check.
#[utoipa::path(post, path = "/balance-checks/{id}/reconcile", tag = "balance-checks", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = Reconcile,
    responses((status = OK, body = BalanceCheck),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Not open, the difference changed, a later check is resolved, or the month is closed", body = Problem, content_type = "application/problem+json")))]
async fn reconcile(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    Json(req): Json<Reconcile>,
) -> Result<axum::Json<BalanceCheck>, Problem> {
    let mut tx = state.pool.begin().await?;
    let after = reconcile_in(&mut tx, principal, id, req.difference).await?;
    tx.commit().await?;
    Ok(axum::Json(after))
}

/// Reconciles `id`, whose difference was `seen`, as a `POST` does.
pub(crate) async fn reconcile_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    seen: Amount,
) -> Result<BalanceCheck, Problem> {
    // One change at a time per check: a second request waits, then finds it
    // done.
    if !store::balance_checks::lock(&mut *db, id).await? {
        return Err(Problem::not_found());
    }
    let row = one(&mut *db, id).await?;
    let h = history(&mut *db, row.account_id, row.commodity_id).await?;
    let before = output(&mut *db, row.clone(), &h, false).await?;
    if before.status != CheckStatus::Open {
        return Err(Problem::conflict("only an open check can be reconciled"));
    }
    settle(&mut *db, principal, &row, &h, before.difference, seen).await?;
    settled(db, id).await
}

/// Deletes the check's adjustments with *Reconciliation*, and returns the
/// check.
#[utoipa::path(delete, path = "/balance-checks/{id}/reconcile", tag = "balance-checks", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = BalanceCheck),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Not reconciled, a later check is resolved, the month is closed, or its transaction has other splits", body = Problem, content_type = "application/problem+json")))]
async fn unreconcile(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<BalanceCheck>, Problem> {
    let mut tx = state.pool.begin().await?;
    let after = unreconcile_in(&mut tx, principal, id).await?;
    tx.commit().await?;
    Ok(axum::Json(after))
}

/// Undoes the reconciliation of `id`, as a `DELETE` does.
pub(crate) async fn unreconcile_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
) -> Result<BalanceCheck, Problem> {
    // One change at a time per check: a second request waits, then finds it
    // done.
    if !store::balance_checks::lock(&mut *db, id).await? {
        return Err(Problem::not_found());
    }
    let row = one(&mut *db, id).await?;
    let h = history(&mut *db, row.account_id, row.commodity_id).await?;
    let this = h
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(Problem::internal)?;
    if this.reconciled.is_empty() {
        return Err(Problem::conflict("this check has no reconciliation"));
    }
    remove_reconciliation(&mut *db, principal, this, &h).await?;
    settled(db, id).await
}

impl BalanceCheck {
    pub(crate) const fn account_id(&self) -> Uuid {
        self.account_id
    }

    /// The ledger's balance less the bank's, if nothing explains it.
    pub(crate) fn open_difference(&self) -> Option<Amount> {
        (self.status == CheckStatus::Open).then_some(self.difference)
    }
}

/// The check now; `None` if there's none.
pub(crate) async fn current(
    db: &mut PgConnection,
    id: Uuid,
) -> Result<Option<BalanceCheck>, Problem> {
    match store::balance_checks::list(&mut *db, Some(id), None, None, None, 1)
        .await?
        .pop()
    {
        Some(row) => {
            let h = history(db, row.account_id, row.commodity_id).await?;
            output(db, row, &h, false).await.map(Some)
        }
        None => Ok(None),
    }
}

/// As the API shows it now, and its version; `None` if there's none.
pub(crate) async fn snapshot(db: &mut PgConnection, id: Uuid) -> Result<Option<Snapshot>, Problem> {
    match current(db, id).await? {
        Some(check) => Snapshot::of(&check, VERSION).map(Some),
        None => Ok(None),
    }
}

/// The check as it stands now.
async fn settled(db: &mut PgConnection, id: Uuid) -> Result<BalanceCheck, Problem> {
    let row = one(db, id).await?;
    let h = history(db, row.account_id, row.commodity_id).await?;
    output(db, row, &h, true).await
}
