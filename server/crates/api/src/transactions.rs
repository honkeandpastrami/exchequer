//! `/api/v1/transactions`. A transaction is created and replaced
//! whole, splits included. Every split is checked by `ledger` before it's
//! stored, and every response carries each split's derived `kind`.

use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use ledger::transaction::TransactionError;
use ledger::{
    AccountId, Amount, Book, CategoryId, Classified, CommodityId, CounterpartyId, Leg as LedgerLeg,
    Month, PartyId, RecurringId, Side, Split as LedgerSplit, TransactionId,
};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use store::audit::Action;
use store::transactions::{Full, SplitRow, TransactionRow};
use time::Date;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::adjustments::{Adjustment, Stored};
use crate::auth::Principal;
use crate::common::{Snapshot, audit, delete_error, write_error};
use crate::conventions::{IfMatch, etag};
use crate::filter::{TransactionFilter, matching};
use crate::ledger_from_store::book_for;
use crate::problem::{Json, ListQuery, Path, Problem};

pub(crate) mod history;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, replace, delete))
        .routes(routes!(imported_rows))
}

pub(crate) const MAX_SPLITS: usize = 200;

// ------------------------------------------------------------- Schemas ----

/// One side of a split: `account_id` (yours) or `counterparty_id` (outside
/// the household). With neither, it's outside the household, unknown who.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Leg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) counterparty_id: Option<Uuid>,
    pub(crate) commodity_id: Uuid,
    /// Positive decimal string, e.g. `"80.00"`.
    #[schema(value_type = String, pattern = r"^[0-9]+(\.[0-9]+)?$", example = "80.00")]
    pub(crate) quantity: Amount,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSplit {
    from: Leg,
    to: Leg,
    /// Who the money was for. Only on income and expenses of liquid
    /// accounts.
    purpose_id: Option<Uuid>,
    /// Only on income and expenses.
    category_id: Option<Uuid>,
    /// The recurring expense or income it pays. Only on expenses, or only on
    /// income, as that one is, and in its commodity.
    recurring_id: Option<Uuid>,
    description: Option<String>,
    /// Settlement payments only: the month (`YYYY-MM`) this payment settles,
    /// when not the month before it's made.
    #[schema(value_type = Option<String>, pattern = r"^[0-9]{4}-[0-9]{2}$", example = "2026-06")]
    settles: Option<Month>,
}

/// Derived from who is on each side; never stored or entered.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Expense,
    Income,
    Transfer,
    Conversion,
}

impl Kind {
    /// `None` for an adjustment, which the API never shows as a split.
    const fn of(k: ledger::Kind) -> Option<Self> {
        match k {
            ledger::Kind::Expense => Some(Self::Expense),
            ledger::Kind::Income => Some(Self::Income),
            ledger::Kind::Transfer => Some(Self::Transfer),
            ledger::Kind::Conversion => Some(Self::Conversion),
            ledger::Kind::Adjustment => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Split {
    from: Leg,
    to: Leg,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recurring_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, pattern = r"^[0-9]{4}-[0-9]{2}$", example = "2026-06")]
    settles: Option<Month>,
    /// Read-only. Money between a liquid and a non-liquid account is an
    /// expense (into it) or income (out of it).
    kind: Kind,
}

/// Where a transaction came from outside Exchequer, such as its ID in the
/// system it was migrated from. Unique per `source`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ExternalRef {
    /// Lowercase letters, digits, `_` or `-`; e.g. `firefly`.
    #[schema(pattern = r"^[a-z0-9_-]{1,32}$", example = "firefly")]
    source: String,
    /// 1-200 characters.
    #[serde(rename = "ref")]
    #[schema(example = "1234")]
    reference: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewTransaction {
    date: Date,
    description: String,
    notes: Option<String>,
    /// Tag names; unknown ones are created.
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    external_refs: Vec<ExternalRef>,
    /// On create: a migration batch to add the transaction to (see
    /// `POST /import-batches`); omitted, the transaction gets a batch of its
    /// own. On replace: omitted or unchanged, since a transaction never
    /// leaves the batch it entered with.
    import_batch_id: Option<Uuid>,
    /// At least one, unless it replaces an opening balance or a
    /// reconciliation: those have none, and keep their date.
    splits: Vec<NewSplit>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Transaction {
    id: Uuid,
    date: Date,
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
    tags: Vec<String>,
    external_refs: Vec<ExternalRef>,
    /// Read-only: the import batch the transaction entered with.
    import_batch_id: Uuid,
    /// Empty for an opening balance or a reconciliation.
    splits: Vec<Split>,
    /// Read-only: the opening balance or reconciliation it is. One is set on
    /// its account, the other made on its balance check.
    #[serde(skip_serializing_if = "Option::is_none")]
    adjustment: Option<Adjustment>,
    /// In a list: what its splits that pass the filter add up to, per
    /// commodity. Those amounts are what a report or a statement with the
    /// same filter counted of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    matched: Option<Vec<CommodityAmount>>,
    #[serde(skip)]
    version: i64,
}

/// An amount of one commodity, at its precision.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CommodityAmount {
    commodity_id: Uuid,
    #[schema(value_type = String, example = "-80.00")]
    amount: Amount,
}

/// One page of transactions, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct TransactionPage {
    items: Vec<Transaction>,
    /// Pass as `cursor` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    /// Every match's `matched` added up, on every page: the aggregate the
    /// filter describes.
    totals: Vec<CommodityAmount>,
}

fn respond(status: StatusCode, t: &Transaction) -> Response {
    (status, etag(t.version), axum::Json(t)).into_response()
}

// ---------------------------------------------------------- Conversion ----

fn side(leg: &Leg, which: &str, index: usize) -> Result<Side, Problem> {
    match (leg.account_id, leg.counterparty_id) {
        (Some(a), None) => Ok(Side::Account(AccountId::from_uuid(a))),
        (None, c) => Ok(Side::Counterparty(c.map(CounterpartyId::from_uuid))),
        (Some(_), Some(_)) => Err(Problem::invalid(format!(
            "split {index}: `{which}` has both account_id and counterparty_id"
        ))),
    }
}

fn ledger_leg(leg: &Leg, which: &str, index: usize) -> Result<LedgerLeg, Problem> {
    Ok(LedgerLeg {
        side: side(leg, which, index)?,
        commodity: CommodityId::from_uuid(leg.commodity_id),
        quantity: leg.quantity,
    })
}

pub(crate) fn ledger_split(s: &NewSplit, index: usize) -> Result<LedgerSplit, Problem> {
    Ok(LedgerSplit {
        from: ledger_leg(&s.from, "from", index)?,
        to: ledger_leg(&s.to, "to", index)?,
        purpose: s.purpose_id.map(PartyId::from_uuid),
        category: s.category_id.map(CategoryId::from_uuid),
        recurring: s.recurring_id.map(RecurringId::from_uuid),
        description: s.description.clone(),
        settles: s.settles,
    })
}

fn leg_from_row(
    account: Option<Uuid>,
    counterparty: Option<Uuid>,
    commodity: Uuid,
    qty: rust_decimal::Decimal,
) -> Leg {
    Leg {
        account_id: account,
        counterparty_id: counterparty,
        commodity_id: commodity,
        quantity: Amount::from_decimal(qty),
    }
}

/// The request form of a stored split (to re-check it with `ledger`).
pub(crate) fn new_split_from_row(r: &SplitRow) -> NewSplit {
    NewSplit {
        from: leg_from_row(
            r.from_account_id,
            r.from_counterparty_id,
            r.from_commodity_id,
            r.from_quantity,
        ),
        to: leg_from_row(
            r.to_account_id,
            r.to_counterparty_id,
            r.to_commodity_id,
            r.to_quantity,
        ),
        purpose_id: r.purpose_id,
        category_id: r.category_id,
        recurring_id: r.recurring_id,
        description: r.description.clone(),
        settles: r.settles.map(Month::of),
    }
}

fn check_count(splits: &[NewSplit]) -> Result<(), Problem> {
    if splits.is_empty() {
        return Err(Problem::invalid("a transaction needs at least one split"));
    }
    if splits.len() > MAX_SPLITS {
        return Err(Problem::invalid(format!("at most {MAX_SPLITS} splits")));
    }
    Ok(())
}

fn ledger_splits(splits: &[NewSplit]) -> Result<Vec<LedgerSplit>, Problem> {
    splits
        .iter()
        .enumerate()
        .map(|(i, s)| ledger_split(s, i))
        .collect()
}

/// Classifies splits with `ledger`, against entities already loaded into
/// `book`. Errors name the split and the rule.
fn classify_with(book: &Book, splits: Vec<LedgerSplit>) -> Result<Vec<Classified>, Problem> {
    let tx = ledger::Transaction {
        id: TransactionId::new(),
        date: Date::MIN,
        description: String::new(),
        notes: None,
        tags: vec![],
        splits,
    };
    tx.classify(book).map_err(|e| match e {
        TransactionError::NoSplits => Problem::invalid(e.to_string()),
        TransactionError::Split { index, error } => Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ledger-rule",
            "Breaks a ledger rule",
        )
        .detail(format!("split {index}: {error}")),
    })
}

/// Checks a request's splits against the database.
async fn classify(db: &mut PgConnection, splits: &[NewSplit]) -> Result<Vec<Classified>, Problem> {
    check_count(splits)?;
    let ledger = ledger_splits(splits)?;
    let book = book_for(db, &ledger).await?;
    let classified = classify_with(&book, ledger)?;
    check_recurring(db, splits, &classified).await?;
    Ok(classified)
}

/// A split pays a recurring expense or income of its own kind and commodity.
async fn check_recurring(
    db: &mut PgConnection,
    splits: &[NewSplit],
    classified: &[Classified],
) -> Result<(), Problem> {
    let ids: Vec<Uuid> = splits.iter().filter_map(|s| s.recurring_id).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let known = store::recurring::list(&mut *db, Some(&ids)).await?;
    for (i, (s, c)) in splits.iter().zip(classified).enumerate() {
        let Some(id) = s.recurring_id else { continue };
        let r = known
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Problem::invalid(format!("split {i}: unknown recurring {id}")))?;
        let (kind, ours) = match c.kind {
            ledger::Kind::Expense => ("expense", &s.from),
            ledger::Kind::Income => ("income", &s.to),
            _ => {
                return Err(Problem::invalid(format!(
                    "split {i}: only an expense or income pays something recurring"
                )));
            }
        };
        if r.kind != kind {
            return Err(Problem::invalid(format!(
                "split {i}: {:?} is a recurring {}, and this is an {kind}",
                r.name, r.kind
            )));
        }
        if r.commodity_id != ours.commodity_id {
            return Err(Problem::invalid(format!(
                "split {i}: {:?} is in another commodity",
                r.name
            )));
        }
    }
    Ok(())
}

/// Whether two versions of a transaction differ at most in what recurring
/// expense or income their splits pay: it moves no money, so a closed month
/// takes it.
fn same_money(a: &Full, b: &Full) -> bool {
    let key = |f: &Full| {
        let splits: Vec<SplitRow> = f
            .splits
            .iter()
            .map(|s| SplitRow {
                recurring_id: None,
                ..s.clone()
            })
            .collect();
        let t = &f.transaction;
        (
            (t.date, t.description.clone(), t.notes.clone()),
            splits,
            f.tags.clone(),
            f.external_refs.clone(),
        )
    };
    key(a) == key(b)
}

fn output(
    id: Uuid,
    version: i64,
    batch: Uuid,
    req: NewTransaction,
    classified: Vec<Classified>,
    stored: &Stored,
) -> Transaction {
    Transaction {
        id,
        import_batch_id: batch,
        date: req.date,
        description: req.description,
        notes: req.notes,
        tags: req.tags,
        external_refs: req.external_refs,
        adjustment: req
            .splits
            .iter()
            .find_map(|s| stored.adjustment(&s.from, &s.to)),
        splits: req
            .splits
            .into_iter()
            .zip(classified)
            .filter_map(|(s, c)| {
                Some(Split {
                    kind: Kind::of(c.kind)?,
                    from: s.from,
                    to: s.to,
                    purpose_id: s.purpose_id,
                    category_id: s.category_id,
                    recurring_id: s.recurring_id,
                    description: s.description,
                    settles: s.settles,
                })
            })
            .collect(),
        matched: None,
        version,
    }
}

/// Rebuilds the API form of stored transactions, kinds included, loading
/// what all of them refer to in one go.
async fn from_full(db: &mut PgConnection, fulls: Vec<Full>) -> Result<Vec<Transaction>, Problem> {
    let requests: Vec<(TransactionRow, NewTransaction)> = fulls
        .into_iter()
        .map(|f| {
            let splits = f.splits.iter().map(new_split_from_row).collect();
            let req = NewTransaction {
                date: f.transaction.date,
                description: f.transaction.description.clone(),
                notes: f.transaction.notes.clone(),
                tags: f.tags,
                external_refs: f
                    .external_refs
                    .into_iter()
                    .map(|(source, reference)| ExternalRef { source, reference })
                    .collect(),
                import_batch_id: Some(f.transaction.import_batch_id),
                splits,
            };
            (f.transaction, req)
        })
        .collect();
    // Stored data passed these checks when written; failing now is a bug.
    let internal = |_| Problem::internal();
    let all: Vec<LedgerSplit> = requests
        .iter()
        .map(|(_, r)| ledger_splits(&r.splits))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?
        .into_iter()
        .flatten()
        .collect();
    let book = book_for(db, &all).await?;
    let stored = Stored::load(db).await?;
    requests
        .into_iter()
        .map(|(t, req)| {
            let splits = ledger_splits(&req.splits).map_err(internal)?;
            let classified = classify_with(&book, splits).map_err(internal)?;
            Ok(output(
                t.id,
                t.version,
                t.import_batch_id,
                req,
                classified,
                &stored,
            ))
        })
        .collect()
}

async fn from_one(db: &mut PgConnection, full: Full) -> Result<Transaction, Problem> {
    from_full(db, vec![full])
        .await?
        .pop()
        .ok_or_else(Problem::internal)
}

/// Validates the request's own fields and normalizes them.
fn normalize(mut req: NewTransaction) -> Result<NewTransaction, Problem> {
    req.description = req.description.trim().to_owned();
    if req.description.is_empty() || req.description.chars().count() > 500 {
        return Err(Problem::invalid("description must be 1-500 characters"));
    }
    let mut tags: Vec<String> = req.tags.iter().map(|t| t.trim().to_owned()).collect();
    if tags.iter().any(|t| t.is_empty() || t.chars().count() > 100) {
        return Err(Problem::invalid("tags must be 1-100 characters"));
    }
    tags.sort();
    tags.dedup();
    req.tags = tags;
    for r in &req.external_refs {
        let source_ok = (1..=32).contains(&r.source.len())
            && r.source
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if !source_ok {
            return Err(Problem::invalid(
                "external_refs: source must be 1-32 of a-z, 0-9, _ or -",
            ));
        }
        if r.reference.is_empty() || r.reference.chars().count() > 200 {
            return Err(Problem::invalid(
                "external_refs: ref must be 1-200 characters",
            ));
        }
    }
    req.external_refs.sort();
    req.external_refs.dedup();
    Ok(req)
}

pub(crate) fn to_full(id: Uuid, batch: Uuid, req: &NewTransaction) -> Full {
    let leg = |l: &Leg| {
        (
            l.account_id,
            l.counterparty_id,
            l.commodity_id,
            l.quantity.as_decimal(),
        )
    };
    Full {
        transaction: TransactionRow {
            id,
            date: req.date,
            description: req.description.clone(),
            notes: req.notes.clone(),
            version: 0,
            import_batch_id: batch,
        },
        splits: req
            .splits
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (fa, fc, fcom, fq) = leg(&s.from);
                let (ta, tc, tcom, tq) = leg(&s.to);
                SplitRow {
                    transaction_id: id,
                    position: i16::try_from(i).unwrap_or(i16::MAX),
                    from_account_id: fa,
                    from_counterparty_id: fc,
                    from_commodity_id: fcom,
                    from_quantity: fq,
                    to_account_id: ta,
                    to_counterparty_id: tc,
                    to_commodity_id: tcom,
                    to_quantity: tq,
                    purpose_id: s.purpose_id,
                    category_id: s.category_id,
                    recurring_id: s.recurring_id,
                    description: s.description.clone(),
                    settles: s.settles.map(|m| m.first_day()),
                }
            })
            .collect(),
        tags: req.tags.clone(),
        external_refs: req
            .external_refs
            .iter()
            .map(|r| (r.source.clone(), r.reference.clone()))
            .collect(),
    }
}

/// Refuses a change to transactions dated in a closed month.
pub(crate) async fn check_open(db: &mut PgConnection, dates: &[Date]) -> Result<(), Problem> {
    match store::settlements::first_closed(&mut *db, dates).await? {
        Some(month) => Err(Problem::month_closed(Month::of(month))),
        None => Ok(()),
    }
}

/// The batch a new transaction joins: the migration batch it names, or a
/// new batch of its own.
pub(crate) async fn batch_for(
    db: &mut PgConnection,
    principal: Principal,
    requested: Option<Uuid>,
) -> Result<Uuid, Problem> {
    let Some(id) = requested else {
        let id = Uuid::now_v7();
        let token = principal.actor().map(|t| *t.as_uuid());
        store::import_batches::insert(&mut *db, id, "manual", None, token).await?;
        return Ok(id);
    };
    let batch = store::import_batches::get(&mut *db, id)
        .await?
        .ok_or_else(|| Problem::invalid(format!("unknown import batch {id}")))?;
    if batch.kind != "migration" {
        return Err(Problem::invalid(
            "only migration batches take new transactions",
        ));
    }
    Ok(id)
}

/// Where adjustments are made, changed and removed.
const ELSEWHERE: &str = "an opening balance is set on its account, and a reconciliation is made \
                         and undone on its balance check";

/// Refuses adjustments: no client enters one as a transaction.
fn no_adjustments(classified: &[Classified]) -> Result<(), Problem> {
    match classified
        .iter()
        .position(|c| c.kind == ledger::Kind::Adjustment)
    {
        Some(i) => Err(Problem::invalid(format!(
            "split {i} is an adjustment: {ELSEWHERE}"
        ))),
        None => Ok(()),
    }
}

fn duplicate_ref() -> String {
    "another transaction already has one of these external_refs".to_owned()
}

// ------------------------------------------------------------ Handlers ----

/// What the transactions list takes besides its filter.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListParams {
    /// Only these transactions.
    #[serde(default)]
    id: Vec<Uuid>,
    /// With `external_ref`: the transaction with this external reference.
    external_source: Option<String>,
    /// With `external_source`.
    external_ref: Option<String>,
    /// Only transactions in this import batch.
    import_batch_id: Option<Uuid>,
    /// Items per page (default 100, max 500).
    limit: Option<u32>,
    /// `next_cursor` from the previous page. Opaque.
    cursor: Option<String>,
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

/// Amounts per commodity, each at its commodity's precision.
async fn at_precision(
    db: &mut PgConnection,
    amounts: &std::collections::BTreeMap<CommodityId, Amount>,
) -> Result<Vec<CommodityAmount>, Problem> {
    let ids: Vec<Uuid> = amounts.keys().map(|c| *c.as_uuid()).collect();
    let scale: std::collections::HashMap<Uuid, u32> = store::commodities::get_many(&mut *db, &ids)
        .await?
        .into_iter()
        .map(|c| (c.id, u32::try_from(c.precision).unwrap_or(0)))
        .collect();
    amounts
        .iter()
        .map(|(c, a)| {
            let id = *c.as_uuid();
            let mut d = a.as_decimal();
            if d.is_zero() {
                d = rust_decimal::Decimal::ZERO;
            }
            d.rescale(*scale.get(&id).ok_or_else(Problem::internal)?);
            Ok(CommodityAmount {
                commodity_id: id,
                amount: Amount::from_decimal(d),
            })
        })
        .collect()
}

/// List the transactions with a split that passes the filter, newest first,
/// each with what of it counts (`matched`), and the totals over every page.
#[utoipa::path(get, path = "/transactions", tag = "transactions", security(("bearer" = [])),
    params(TransactionFilter, ListParams),
    responses((status = OK, body = TransactionPage),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn list(
    State(state): State<AppState>,
    ListQuery(filter): ListQuery<TransactionFilter>,
    ListQuery(p): ListQuery<ListParams>,
) -> Result<axum::Json<TransactionPage>, Problem> {
    let after = p.cursor.as_deref().map(parse_cursor).transpose()?;
    let limit = usize::try_from(p.limit.unwrap_or(100).clamp(1, 500)).unwrap_or(100);
    let external_ref = match (p.external_source, p.external_ref) {
        (Some(s), Some(r)) => Some((s, r)),
        (None, None) => None,
        _ => {
            return Err(Problem::invalid(
                "external_source and external_ref go together",
            ));
        }
    };
    let mut conn = state.pool.acquire().await?;
    let mut matched = matching(&state, &mut conn, &filter).await?;
    if !p.id.is_empty() || p.import_batch_id.is_some() || external_ref.is_some() {
        let only: std::collections::HashSet<Uuid> =
            store::transactions::ids_with(&mut *conn, p.import_batch_id, external_ref)
                .await?
                .into_iter()
                .collect();
        matched
            .transactions
            .retain(|m| only.contains(&m.id) && (p.id.is_empty() || p.id.contains(&m.id)));
        matched.totals.clear();
        for m in &matched.transactions {
            for (c, a) in &m.amounts {
                let sum = matched.totals.entry(*c).or_default();
                *sum = sum.checked_add(*a).map_err(|_| Problem::internal())?;
            }
        }
    }
    let rest = matched
        .transactions
        .iter()
        .skip_while(|m| after.is_some_and(|a| (m.date, m.id) >= a));
    let page: Vec<_> = rest.take(limit + 1).collect();
    let more = page.len() > limit;
    let page = &page[..page.len().min(limit)];

    let ids: Vec<Uuid> = page.iter().map(|m| m.id).collect();
    let rows = store::transactions::rows(&mut *conn, &ids).await?;
    let fulls = store::transactions::complete(&mut conn, rows).await?;
    let mut items = from_full(&mut conn, fulls).await?;
    for (t, m) in items.iter_mut().zip(page) {
        t.matched = Some(at_precision(&mut conn, &m.amounts).await?);
    }
    Ok(axum::Json(TransactionPage {
        next_cursor: if more {
            items.last().map(|t| format!("{}_{}", t.date, t.id))
        } else {
            None
        },
        items,
        totals: at_precision(&mut conn, &matched.totals).await?,
    }))
}

/// Get one transaction.
#[utoipa::path(get, path = "/transactions/{id}", tag = "transactions", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = Transaction, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn get(State(state): State<AppState>, Path(id): Path<Uuid>) -> Result<Response, Problem> {
    let mut conn = state.pool.acquire().await?;
    let full = store::transactions::get(&mut conn, id, false)
        .await?
        .ok_or_else(Problem::not_found)?;
    Ok(respond(StatusCode::OK, &from_one(&mut conn, full).await?))
}

/// Create a transaction with its splits.
#[utoipa::path(post, path = "/transactions", tag = "transactions", security(("bearer" = [])),
    request_body = NewTransaction,
    responses((status = CREATED, body = Transaction, headers(("ETag" = String), ("Location" = String))),
              (status = CONFLICT, description = "Dated in a closed month, or a duplicate external ref", body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, description = "Invalid, breaks a ledger rule, or is an adjustment", body = Problem, content_type = "application/problem+json")))]
async fn create(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<NewTransaction>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let id = Uuid::now_v7();
    let created = create_as(&mut tx, principal, id, req).await?;
    tx.commit().await?;
    let mut res = respond(StatusCode::CREATED, &created);
    if let Ok(loc) = format!("/api/v1/transactions/{id}").parse() {
        res.headers_mut().insert(header::LOCATION, loc);
    }
    Ok(res)
}

/// Replace a transaction entirely, splits and tags included.
#[utoipa::path(put, path = "/transactions/{id}", tag = "transactions", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    request_body = NewTransaction,
    responses((status = OK, body = Transaction, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Dated in a closed month, or a duplicate external ref", body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_FAILED, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_REQUIRED, body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, description = "Invalid, breaks a ledger rule, or is an adjustment", body = Problem, content_type = "application/problem+json")))]
async fn replace(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(req): Json<NewTransaction>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let after = update_in(&mut tx, principal, id, version, req).await?;
    tx.commit().await?;
    Ok(respond(StatusCode::OK, &after))
}

/// Delete a transaction.
#[utoipa::path(delete, path = "/transactions/{id}", tag = "transactions", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Dated in a closed month, or an adjustment", body = Problem, content_type = "application/problem+json"),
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

/// As the API shows it now, and its version; `None` if there's none.
pub(crate) async fn snapshot(db: &mut PgConnection, id: Uuid) -> Result<Option<Snapshot>, Problem> {
    let Some(full) = store::transactions::get(&mut *db, id, false).await? else {
        return Ok(None);
    };
    let item = from_one(db, full).await?;
    Snapshot::of(&item, item.version).map(Some)
}

/// Creates a transaction as `id`, in a batch of its own or the migration
/// batch it names, with every check a `POST` makes, and records it.
pub(crate) async fn create_as(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    req: NewTransaction,
) -> Result<Transaction, Problem> {
    let req = normalize(req)?;
    check_open(&mut *db, &[req.date]).await?;
    no_adjustments(&classify(&mut *db, &req.splits).await?)?;
    let batch = batch_for(&mut *db, principal, req.import_batch_id).await?;
    book_as(db, principal, id, req, batch).await
}

/// Changes `id` from this version, with every check a `PUT` makes, and
/// records it.
pub(crate) async fn update_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
    req: NewTransaction,
) -> Result<Transaction, Problem> {
    let req = normalize(req)?;
    let before = store::transactions::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    if before.transaction.version != version {
        return Err(Problem::stale());
    }
    let batch = before.transaction.import_batch_id;
    if req.import_batch_id.is_some_and(|b| b != batch) {
        return Err(Problem::invalid(
            "import_batch_id never changes: omit it or send the current one",
        ));
    }
    let mut full = to_full(id, batch, &req);
    if !same_money(&before, &full) {
        check_open(&mut *db, &[before.transaction.date, req.date]).await?;
    }
    let kept = before.splits.clone();
    let before = from_one(&mut *db, before).await?;
    if before.adjustment.is_some() {
        // Its words can change; what it does to the account can't.
        if !req.splits.is_empty() || req.date != before.date {
            return Err(Problem::invalid(format!("it's an adjustment: {ELSEWHERE}")));
        }
        full.splits = kept;
    } else {
        no_adjustments(&classify(&mut *db, &req.splits).await?)?;
    }
    store::transactions::upsert(&mut *db, &full)
        .await
        .map_err(|e| write_error(e, duplicate_ref))?;
    let after = store::transactions::get(&mut *db, id, false)
        .await?
        .ok_or_else(Problem::internal)?;
    let after = from_one(&mut *db, after).await?;
    audit(
        &mut *db,
        principal,
        Action::Update,
        "transaction",
        id,
        Some(&before),
        Some(&after),
    )
    .await?;
    Ok(after)
}

/// Says what recurring expense or income each of a transaction's splits pays,
/// given its position and what it paid, and records it.
pub(crate) async fn set_recurring(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    set: impl Fn(i16, Option<Uuid>) -> Option<Uuid>,
) -> Result<(), Problem> {
    let mut full = store::transactions::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    let before = from_one(&mut *db, full.clone()).await?;
    for s in &mut full.splits {
        s.recurring_id = set(s.position, s.recurring_id);
    }
    store::transactions::upsert(&mut *db, &full).await?;
    let after = store::transactions::get(&mut *db, id, false)
        .await?
        .ok_or_else(Problem::internal)?;
    let after = from_one(&mut *db, after).await?;
    audit(
        db,
        principal,
        Action::Update,
        "transaction",
        id,
        Some(&before),
        Some(&after),
    )
    .await
}

/// Deletes `id` at this version, with every check a `DELETE` makes, and
/// records it.
pub(crate) async fn delete_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
) -> Result<(), Problem> {
    let current = store::transactions::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    if current.transaction.version != version {
        return Err(Problem::stale());
    }
    let current = from_one(&mut *db, current).await?;
    if current.adjustment.is_some() {
        return Err(Problem::conflict(format!(
            "it's an adjustment: {ELSEWHERE}"
        )));
    }
    delete_one(db, principal, id).await
}

/// Deletes a transaction, if its month is open, and records it.
pub(crate) async fn delete_one(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
) -> Result<(), Problem> {
    let before = store::transactions::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    check_open(&mut *db, &[before.transaction.date]).await?;
    let before = from_one(&mut *db, before).await?;
    store::transactions::delete(&mut *db, id)
        .await
        .map_err(delete_error)?;
    audit(
        db,
        principal,
        Action::Delete,
        "transaction",
        id,
        Some(&before),
        None,
    )
    .await
}

impl Leg {
    pub(crate) const fn new(
        account_id: Option<Uuid>,
        counterparty_id: Option<Uuid>,
        commodity_id: Uuid,
        quantity: Amount,
    ) -> Self {
        Self {
            account_id,
            counterparty_id,
            commodity_id,
            quantity,
        }
    }
}

impl NewSplit {
    /// What it does to accounts: (account, commodity, signed quantity).
    pub(crate) fn moves(&self) -> impl Iterator<Item = (Uuid, Uuid, Amount)> + use<> {
        let of = |leg: &Leg, quantity| leg.account_id.map(|a| (a, leg.commodity_id, quantity));
        [
            of(&self.from, -self.from.quantity),
            of(&self.to, self.to.quantity),
        ]
        .into_iter()
        .flatten()
    }

    pub(crate) const fn new(
        from: Leg,
        to: Leg,
        purpose_id: Option<Uuid>,
        category_id: Option<Uuid>,
        recurring_id: Option<Uuid>,
        description: Option<String>,
    ) -> Self {
        Self {
            from,
            to,
            purpose_id,
            category_id,
            recurring_id,
            description,
            settles: None,
        }
    }
}

impl NewTransaction {
    /// These splits, no notes, tags or references.
    pub(crate) const fn of(date: Date, description: String, splits: Vec<NewSplit>) -> Self {
        Self {
            date,
            description,
            notes: None,
            tags: Vec::new(),
            external_refs: Vec::new(),
            import_batch_id: None,
            splits,
        }
    }

    /// One split, no notes, tags or references.
    pub(crate) fn single(
        date: Date,
        description: String,
        from: Leg,
        to: Leg,
        purpose_id: Option<Uuid>,
        category_id: Option<Uuid>,
        recurring_id: Option<Uuid>,
    ) -> Self {
        Self {
            date,
            description,
            notes: None,
            tags: Vec::new(),
            external_refs: Vec::new(),
            import_batch_id: None,
            splits: vec![NewSplit {
                from,
                to,
                purpose_id,
                category_id,
                recurring_id,
                description: None,
                settles: None,
            }],
        }
    }

    /// `ours` (its quantity signed: added to the account, or taken out)
    /// against a built-in counterparty that adjusts.
    pub(crate) fn adjustment(date: Date, description: &str, ours: Leg, with: Uuid) -> Self {
        let size = Amount::from_decimal(ours.quantity.as_decimal().abs());
        let theirs = Leg::new(None, Some(with), ours.commodity_id, size);
        let taken = ours.quantity.as_decimal().is_sign_negative();
        let ours = Leg {
            quantity: size,
            ..ours
        };
        let (from, to) = if taken {
            (ours, theirs)
        } else {
            (theirs, ours)
        };
        Self::single(date, description.to_owned(), from, to, None, None, None)
    }

    /// With these tags, by name.
    pub(crate) fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }
}

/// Creates a transaction in `batch`, with every check a `POST` makes, and
/// records it.
pub(crate) async fn create_in(
    db: &mut PgConnection,
    principal: Principal,
    req: NewTransaction,
    batch: Uuid,
) -> Result<Transaction, Problem> {
    let classified = classify(&mut *db, &req.splits).await?;
    no_adjustments(&classified)?;
    book(db, principal, req, batch).await
}

/// [`create_in`], adjustments included: for a balance check's
/// reconciliation.
pub(crate) async fn book(
    db: &mut PgConnection,
    principal: Principal,
    req: NewTransaction,
    batch: Uuid,
) -> Result<Transaction, Problem> {
    book_as(db, principal, Uuid::now_v7(), req, batch).await
}

async fn book_as(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    req: NewTransaction,
    batch: Uuid,
) -> Result<Transaction, Problem> {
    let req = normalize(req)?;
    check_open(&mut *db, &[req.date]).await?;
    let classified = classify(&mut *db, &req.splits).await?;
    let version = store::transactions::upsert(&mut *db, &to_full(id, batch, &req))
        .await
        .map_err(|e| write_error(e, duplicate_ref))?;
    let stored = Stored::load(&mut *db).await?;
    let created = output(id, version, batch, req, classified, &stored);
    audit(
        db,
        principal,
        Action::Create,
        "transaction",
        id,
        None,
        Some(&created),
    )
    .await?;
    Ok(created)
}

impl Transaction {
    pub(crate) const fn id(&self) -> Uuid {
        self.id
    }
}

/// A bank row behind a transaction, and a file it came in.
#[derive(Debug, Serialize, ToSchema)]
pub struct ImportedRow {
    account_id: Uuid,
    /// The row's ID: the bank's own, or a hash of its date, description and
    /// amount.
    fingerprint: String,
    /// The file it came in (its SHA-256); absent for rows recorded another
    /// way, such as by a migration.
    #[serde(skip_serializing_if = "Option::is_none")]
    file_sha256: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        with = "time::serde::rfc3339::option"
    )]
    imported_at: Option<time::OffsetDateTime>,
    /// The row's fields as that file had them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    raw: Option<serde_json::Value>,
}

/// The bank rows a transaction was imported from or matched, one entry per
/// row and file.
#[utoipa::path(get, path = "/transactions/{id}/imported-rows", tag = "transactions", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = Vec<ImportedRow>),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn imported_rows(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Vec<ImportedRow>>, Problem> {
    let mut db = state.pool.acquire().await?;
    store::transactions::get(&mut db, id, false)
        .await?
        .ok_or_else(Problem::not_found)?;
    let rows = store::imports::rows_of_transaction(&mut *db, id).await?;
    Ok(axum::Json(
        rows.into_iter()
            .map(|r| ImportedRow {
                account_id: r.account_id,
                fingerprint: r.fingerprint,
                file_sha256: r.file_sha256,
                imported_at: r.imported_at,
                raw: r.raw,
            })
            .collect(),
    ))
}
