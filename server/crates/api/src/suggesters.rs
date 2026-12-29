//! `/api/v1/suggesters`: measuring local AI, and
//! remote AI after it, on the ledger's own past.
#![allow(
    clippy::disallowed_types,
    reason = "backtest measures are fractions, not money; never stored"
)]

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::extract::State;
use ledger::Month;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use suggest::backtest::{self, BINS};
use time::Date;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::params::{BACKTEST_MONTHS, BACKTEST_REMOTE_MONTHS};
use crate::problem::{Problem, Query};
use crate::staging::Label;
use crate::suggestions::{catalog, history};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(backtest))
        .routes(routes!(labeled))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BacktestParams {
    /// First month, `YYYY-MM`.
    #[param(value_type = String)]
    from: Month,
    /// Last month, `YYYY-MM`; `from` if omitted (at most 24 months in all).
    #[param(value_type = Option<String>)]
    to: Option<Month>,
    /// The local method to measure, as configured (`ranked-v1`); the
    /// server's own if omitted.
    method: Option<String>,
    /// Also ask remote AI, as configured, about what the method leaves
    /// unsure (at most 3 months). Its requests are real ones, billed.
    #[serde(default)]
    remote: bool,
}

/// Guesses by confidence: those from `from` up to the next bin's `from`
/// (the last bin includes 1000).
#[derive(Debug, Serialize, ToSchema)]
pub struct Bin {
    /// Per mille.
    from: u16,
    guesses: u32,
    right: u32,
}

/// The usual measures, as fractions (null without a denominator). A row
/// not guessed counts against recall and accuracy, not precision; each row
/// has one true value, so accuracy is the micro recall. Macro means are
/// over the classes (values, or accounts) either true or guessed, a class
/// never guessed or never true counting 0.
#[derive(Debug, Serialize, ToSchema)]
pub struct Metrics {
    /// Rows (or statements).
    samples: u32,
    /// Guessed, of the samples.
    coverage: Option<f64>,
    /// Right, of the guesses.
    precision: Option<f64>,
    /// Right, of the samples.
    recall: Option<f64>,
    f1: Option<f64>,
    accuracy: Option<f64>,
    macro_precision: Option<f64>,
    macro_recall: Option<f64>,
    macro_f1: Option<f64>,
}

impl From<backtest::Metrics> for Metrics {
    fn from(m: backtest::Metrics) -> Self {
        Self {
            samples: m.samples,
            coverage: m.coverage,
            precision: m.precision,
            recall: m.recall,
            f1: m.f1,
            accuracy: m.accuracy,
            macro_precision: m.macro_precision,
            macro_recall: m.macro_recall,
            macro_f1: m.macro_f1,
        }
    }
}

/// Guesses against what the ledger says.
#[derive(Debug, Serialize, ToSchema)]
pub struct Score {
    /// Rows (or statements) asked about.
    asked: u32,
    /// Of them, those with a guess.
    guessed: u32,
    /// Of them, those guessed right.
    right: u32,
    /// Guesses at 900 or more, which commit would take.
    confident: u32,
    confident_right: u32,
    bins: Vec<Bin>,
    /// Over all guesses.
    all: Metrics,
    /// Over guesses at 900 or more only.
    confident_only: Metrics,
}

impl From<backtest::Score> for Score {
    fn from(s: backtest::Score) -> Self {
        Self {
            all: s.metrics(false).into(),
            confident_only: s.metrics(true).into(),
            asked: s.asked,
            guessed: s.guessed,
            right: s.correct,
            confident: s.confident,
            confident_right: s.confident_correct,
            bins: (0u16..)
                .zip(s.bins)
                .take(BINS)
                .map(|(i, (guesses, right))| Bin {
                    from: i * 100,
                    guesses,
                    right,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabelScore {
    label: Label,
    #[serde(flatten)]
    score: Score,
}

/// One level's share: of the rows (or statements), those whose final
/// suggestion it made, and how right they were.
#[derive(Debug, Serialize, ToSchema)]
pub struct BacktestLevel {
    /// `local` or `remote`.
    kind: String,
    name: String,
    version: String,
    /// What it records as its details (e.g. its data's snapshot).
    #[schema(value_type = Object)]
    details: serde_json::Value,
    labels: Vec<LabelScore>,
    accounts: Score,
}

fn label_scores(s: BTreeMap<suggest::Label, backtest::Score>) -> Vec<LabelScore> {
    s.into_iter()
        .map(|(l, score)| LabelScore {
            label: Label::from(l),
            score: score.into(),
        })
        .collect()
}

/// One month: the levels built from everything before it, then asked about
/// its transactions.
#[derive(Debug, Serialize, ToSchema)]
pub struct BacktestMonth {
    #[schema(value_type = String)]
    month: Month,
    /// Labeled transactions they learned from.
    trained_on: u64,
    /// The month's transactions, each asked its labels with its account
    /// known: the final suggestions, whichever level made them.
    labels: Vec<LabelScore>,
    /// Each account's transactions in the month, as one statement asked its
    /// account.
    accounts: Score,
    /// Per level, in order.
    levels: Vec<BacktestLevel>,
}

/// All months together.
#[derive(Debug, Serialize, ToSchema)]
pub struct BacktestTotal {
    labels: Vec<LabelScore>,
    accounts: Score,
    /// Per level, in order.
    levels: Vec<BacktestLevel>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Backtest {
    /// The method measured (`<name>-v<version>`).
    method: String,
    /// Whether remote AI was asked too.
    remote: bool,
    months: Vec<BacktestMonth>,
    total: BacktestTotal,
}

fn level(l: backtest::Level) -> BacktestLevel {
    BacktestLevel {
        kind: l.suggester.kind.as_str().to_owned(),
        name: l.suggester.name,
        version: l.suggester.version,
        details: l.suggester.details,
        labels: label_scores(l.labels),
        accounts: l.accounts.into(),
    }
}

/// `into`'s scores plus `from`'s.
fn merge(
    into: &mut BTreeMap<suggest::Label, backtest::Score>,
    from: &BTreeMap<suggest::Label, backtest::Score>,
) {
    for (l, s) in from {
        into.entry(*l).or_default().merge(s);
    }
}

/// Measure a local AI method, alone or with remote AI after it, on the
/// ledger's own past. For each month, the method learns from
/// everything before it, then suggests labels for the month's transactions
/// (between one of your accounts and the outside) as if they were being
/// imported, and an account for each account's transactions; remote AI, if
/// asked, is shown what's before the month and asked about what the method
/// left unsure. The guesses are compared with the ledger. Reads only;
/// nothing is stored.
#[utoipa::path(get, path = "/suggesters/backtest", tag = "suggesters", security(("bearer" = [])),
    params(BacktestParams),
    responses((status = OK, body = Backtest),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn backtest(
    State(state): State<AppState>,
    Query(p): Query<BacktestParams>,
) -> Result<axum::Json<Backtest>, Problem> {
    let method = match p.method.as_deref() {
        Some(id) => suggest_local_ai::method(id).ok_or_else(|| {
            let known: Vec<String> = suggest_local_ai::METHODS.iter().map(|m| m.id()).collect();
            Problem::invalid(format!(
                "method: no such method (known: {})",
                known.join(", ")
            ))
        })?,
        None => state
            .suggestions
            .local()
            .ok_or_else(|| Problem::invalid("method: local AI is off; name a method"))?,
    };
    let to = p.to.unwrap_or(p.from);
    let mut months = vec![p.from];
    while months.last().is_some_and(|m| *m < to) && months.len() <= BACKTEST_MONTHS {
        months.push(months[months.len() - 1].next());
    }
    let max = if p.remote {
        BACKTEST_REMOTE_MONTHS
    } else {
        BACKTEST_MONTHS
    };
    if to < p.from || months.len() > max {
        return Err(Problem::invalid(format!("from..to must be 1-{max} months")));
    }
    let remote = match (p.remote, state.suggestions.remote()) {
        (false, _) => None,
        (true, Some(r)) => Some(r.clone()),
        (true, None) => return Err(Problem::invalid("remote: remote AI isn't configured")),
    };
    let mut db = state.pool.acquire().await?;
    let history = history(&mut db).await?;
    let catalog = match remote {
        Some(_) => Some(catalog(&mut db).await?),
        None => None,
    };
    drop(db);
    let reports = tokio::task::spawn_blocking(move || {
        let build = |past: &suggest::History| -> Vec<Arc<dyn suggest::Suggester>> {
            let local: Arc<dyn suggest::Suggester> =
                Arc::from(method.train(past, method.learn(past).as_ref()));
            let mut levels = vec![local.clone()];
            if let (Some(r), Some(c)) = (&remote, &catalog) {
                levels.push(Arc::new(r.level(past, c, Some(local))));
            }
            levels
        };
        months
            .into_iter()
            .map(|m| {
                (
                    m,
                    backtest::run_stack(&build, &history, m.first_day(), m.next().first_day()),
                )
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|_| Problem::internal())?;
    let mut labels = BTreeMap::new();
    let mut accounts = backtest::Score::default();
    let mut levels: Vec<backtest::Level> = Vec::new();
    for (_, r) in &reports {
        merge(&mut labels, &r.labels);
        accounts.merge(&r.accounts);
        for (i, l) in r.levels.iter().enumerate() {
            match levels.get_mut(i) {
                Some(t) => {
                    merge(&mut t.labels, &l.labels);
                    t.accounts.merge(&l.accounts);
                    // The latest month's identity.
                    t.suggester = l.suggester.clone();
                }
                None => levels.push(l.clone()),
            }
        }
    }
    let total = BacktestTotal {
        labels: label_scores(labels),
        accounts: accounts.into(),
        levels: levels.into_iter().map(level).collect(),
    };
    Ok(axum::Json(Backtest {
        method: method.id(),
        remote: p.remote,
        months: reports
            .into_iter()
            .map(|(month, r)| BacktestMonth {
                month,
                trained_on: u64::try_from(r.trained_on).unwrap_or(u64::MAX),
                labels: label_scores(r.labels),
                accounts: r.accounts.into(),
                levels: r.levels.into_iter().map(level).collect(),
            })
            .collect(),
        total,
    }))
}

/// What local AI learns from, and how its and remote AI's answers turned out:
/// to try other methods on, away from the server.
#[derive(Debug, Serialize, ToSchema)]
pub struct Labeled {
    accounts: Vec<LabeledAccount>,
    counterparties: Vec<Named>,
    /// The built-in Cash, a counterparty.
    cash: Option<Uuid>,
    categories: Vec<Named>,
    parties: Vec<LabeledParty>,
    recurring: Vec<LabeledRecurring>,
    /// By date. A transfer is there twice, once from each account.
    examples: Vec<LabeledExample>,
    /// Oldest first.
    answers: Vec<LabeledAnswer>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Named {
    id: Uuid,
    name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledAccount {
    id: Uuid,
    name: String,
    kind: String,
    owner: Uuid,
    liquid: bool,
    archived: bool,
    /// The last four of each number it's known by.
    numbers: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledParty {
    id: Uuid,
    name: String,
    kind: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledRecurring {
    id: Uuid,
    name: String,
    income: bool,
    commodity: Uuid,
    dues: Vec<LabeledDue>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledDue {
    #[schema(value_type = String)]
    date: Date,
    #[schema(value_type = String)]
    expected: Decimal,
    /// The transaction that paid it.
    paid_by: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledExample {
    transaction: Uuid,
    account: Uuid,
    #[schema(value_type = String)]
    date: Date,
    /// Signed: positive into the account.
    #[schema(value_type = String)]
    amount: Decimal,
    description: String,
    /// The bank's own text, if it came with a bank row.
    bank_description: Option<String>,
    /// The bank's fields that say what kind of transaction it is.
    #[schema(value_type = Object)]
    bank_fields: serde_json::Value,
    counterparty: Option<Uuid>,
    /// For a transfer: the other account.
    transfer_account: Option<Uuid>,
    category: Option<Uuid>,
    purpose: Option<Uuid>,
    recurring: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledAnswer {
    transaction: Uuid,
    label: String,
    /// The suggester's level, name and version.
    level: String,
    name: String,
    version: String,
    suggested: Option<Uuid>,
    /// Per mille.
    confidence: i16,
    committed: Option<Uuid>,
    /// For a row added in parts: what each was given.
    parts: Option<Vec<Option<Uuid>>>,
    /// Whether it was the suggestion shown.
    shown: bool,
    /// `person` or `agent`, if one set what was committed.
    chosen_by: Option<String>,
}

/// The labeled transactions local AI learns from, and every answer AI gave for
/// a committed row, with what was committed. Your accounts' numbers are their
/// last four only; the bank's texts are as the bank wrote them.
#[utoipa::path(get, path = "/suggesters/labeled", tag = "suggesters", security(("bearer" = [])),
    responses((status = OK, body = Labeled)))]
async fn labeled(State(state): State<AppState>) -> Result<axum::Json<Labeled>, Problem> {
    // One moment's data: a commit meanwhile is wholly in it or not.
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let history = history(&mut tx).await?;
    let catalog = catalog(&mut tx).await?;
    let mut bank: HashMap<(Uuid, Uuid), serde_json::Value> = store::history::bank_rows(&mut *tx)
        .await?
        .into_iter()
        .map(|r| ((r.transaction_id, r.account_id), r.raw))
        .collect();
    let answers = store::history::answers(&mut *tx).await?;
    drop(tx);
    let named = |v: Vec<(Uuid, String)>| -> Vec<Named> {
        v.into_iter().map(|(id, name)| Named { id, name }).collect()
    };
    let names: HashMap<Uuid, String> = catalog.recurring.into_iter().collect();
    let liquid: HashMap<Uuid, bool> = history.accounts.iter().map(|a| (a.id, a.liquid)).collect();
    Ok(axum::Json(Labeled {
        accounts: catalog
            .accounts
            .into_iter()
            .map(|a| LabeledAccount {
                liquid: liquid.get(&a.id).copied().unwrap_or(true),
                id: a.id,
                name: a.name,
                kind: a.kind,
                owner: a.owner,
                archived: a.archived,
                numbers: a.numbers,
            })
            .collect(),
        counterparties: named(catalog.counterparties),
        cash: catalog.cash,
        categories: named(catalog.categories),
        parties: catalog
            .parties
            .into_iter()
            .map(|p| LabeledParty {
                id: p.id,
                name: p.name,
                kind: p.kind,
            })
            .collect(),
        recurring: history
            .recurring
            .into_iter()
            .map(|r| LabeledRecurring {
                name: names.get(&r.id).cloned().unwrap_or_default(),
                id: r.id,
                income: r.income,
                commodity: r.commodity,
                dues: r
                    .dues
                    .into_iter()
                    .map(|d| LabeledDue {
                        date: d.date,
                        expected: d.expected,
                        paid_by: d.paid_by,
                    })
                    .collect(),
            })
            .collect(),
        examples: history
            .examples
            .into_iter()
            .map(|e| {
                let raw = bank.remove(&(e.transaction, e.account)).unwrap_or_default();
                LabeledExample {
                    transaction: e.transaction,
                    account: e.account,
                    date: e.date,
                    amount: e.amount,
                    description: e.description,
                    bank_description: raw.as_object().and_then(bank_import::description),
                    bank_fields: suggest_remote_ai::bank_fields(&raw),
                    counterparty: e.labels.counterparty.id(),
                    transfer_account: e.labels.counterparty.account(),
                    category: e.labels.category.id(),
                    purpose: e.labels.purpose.id(),
                    recurring: e.labels.recurring.id(),
                }
            })
            .collect(),
        answers: answers
            .into_iter()
            .map(|a| LabeledAnswer {
                transaction: a.transaction_id,
                label: a.label,
                level: a.kind,
                name: a.name,
                version: a.version,
                suggested: a.suggested,
                confidence: a.confidence,
                committed: a.committed,
                parts: a.parts,
                shown: a.shown,
                chosen_by: a.chosen_by,
            })
            .collect(),
    }))
}
