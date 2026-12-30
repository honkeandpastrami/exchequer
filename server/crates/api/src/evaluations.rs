//! `/api/v1/suggesters/evaluations`: comparing versions of local AI and of
//! remote AI's questions, on the ledger's own past, with those in use. One
//! runs in the background, on request only.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use external_calls::decision::{Decide, Decision, Error, Question};
use ledger::Month;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use store::evaluations::EvaluationRow;
use suggest::evaluation::{self, Counts, Outcomes, Tally};
use suggest::{History, Method, Suggester};
use suggest_remote_ai::{Catalog, QUESTIONS, Remote, params::IN_USE};
use time::OffsetDateTime;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::common::id_cursor;
use crate::conventions::{Page, PageParams};
use crate::params::{EVALUATION_MONTHS, EVALUATION_MOST_MONTHS};
use crate::problem::{Json, Path, Problem, Query};
use crate::suggestions::{catalog, history};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(versions))
        .routes(routes!(list, create))
        .routes(routes!(delete))
}

/// Which evaluation runs, and how to stop it.
pub(crate) type Running = Arc<Mutex<Option<(Uuid, Arc<AtomicBool>)>>>;

/// The versions of AI this server has.
#[derive(Debug, Serialize, ToSchema)]
pub struct Versions {
    local: Vec<LocalVersion>,
    questions: Vec<QuestionsVersion>,
    /// Whether remote AI is configured.
    remote: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LocalVersion {
    /// `<name>-v<version>`.
    id: String,
    in_use: bool,
}

/// What remote AI is asked, and shown.
#[derive(Debug, Serialize, ToSchema)]
pub struct QuestionsVersion {
    version: u32,
    in_use: bool,
}

/// The versions of local AI and of remote AI's questions.
#[utoipa::path(get, path = "/suggesters", tag = "suggesters", security(("bearer" = [])),
    responses((status = OK, body = Versions)))]
async fn versions(State(state): State<AppState>) -> axum::Json<Versions> {
    let used = state.suggestions.local().map(Method::id);
    let remote = state.suggestions.remote().is_some();
    axum::Json(Versions {
        local: suggest_local_ai::METHODS
            .iter()
            .map(|m| LocalVersion {
                in_use: used.as_ref() == Some(&m.id()),
                id: m.id(),
            })
            .collect(),
        questions: QUESTIONS
            .iter()
            .map(|v| QuestionsVersion {
                version: *v,
                in_use: remote && *v == IN_USE,
            })
            .collect(),
        remote,
    })
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewEvaluation {
    /// How many of the ledger's last whole months, at most 24; 6 if omitted.
    months: Option<u8>,
    /// Whether remote AI is asked what local AI leaves unsure. Its requests
    /// are real ones, billed; an evaluation without it says how many.
    #[serde(default)]
    remote: bool,
    /// The versions of local AI compared with the one in use; all if omitted.
    local: Option<Vec<String>>,
    /// The versions of the questions compared with the one in use; all if
    /// omitted.
    questions: Option<Vec<u32>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationState {
    Running,
    Done,
    Failed,
}

/// Each version learned from everything before a month, then suggested that
/// month's labels and accounts, for each month of the period.
#[derive(Debug, Serialize, ToSchema)]
pub struct Evaluation {
    id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[schema(value_type = String)]
    from: Month,
    #[schema(value_type = String)]
    to: Month,
    /// Whether remote AI was asked.
    remote: bool,
    state: EvaluationState,
    months: i16,
    months_done: i16,
    /// Why it failed.
    failure: Option<String>,
    result: Option<EvaluationResult>,
}

/// Counts only: nothing in it names anything in the ledger.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EvaluationResult {
    transactions: u32,
    /// What's in use first.
    versions: Vec<EvaluatedVersion>,
    /// Requests to remote AI: those made, or those it would take; null if it
    /// isn't configured.
    requests: Option<u32>,
    /// Requests the service refused.
    refused: u32,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EvaluatedVersion {
    /// None if local AI is off.
    local: Option<String>,
    /// The questions remote AI was asked; none if it wasn't.
    questions: Option<u32>,
    in_use: bool,
    labels: Vec<EvaluatedLabel>,
    /// Transactions with every label right.
    all_right: u32,
    /// Transactions with every label confident.
    all_sure: u32,
    /// Transactions with every label confident and right.
    all_sure_right: u32,
    /// The labels' suggestions by confidence.
    bins: Vec<Bin>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EvaluatedLabel {
    /// `counterparty`, `category`, `purpose`, `recurring`, or a statement's
    /// `account`.
    label: String,
    asked: u32,
    right: u32,
    /// Suggested at 900 or more, which commit would take.
    sure: u32,
    sure_right: u32,
    /// Right where what's in use isn't.
    gained: u32,
    /// Not right where what's in use is.
    lost: u32,
}

/// Suggestions by confidence: those from `from` up to the next bin's `from`
/// (the last bin includes 1000).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Bin {
    /// Per mille.
    from: u16,
    guesses: u32,
    right: u32,
}

impl TryFrom<EvaluationRow> for Evaluation {
    type Error = Problem;

    fn try_from(r: EvaluationRow) -> Result<Self, Problem> {
        let from = Month::of(r.first_month);
        let to = (1..r.months).fold(from, |m, _| m.next());
        Ok(Self {
            id: r.id,
            created_at: r.created_at,
            from,
            to,
            remote: r.remote,
            state: match r.state.as_str() {
                "running" => EvaluationState::Running,
                "done" => EvaluationState::Done,
                _ => EvaluationState::Failed,
            },
            months: r.months,
            months_done: r.months_done,
            failure: r.failure,
            result: r
                .result
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| Problem::internal())?,
        })
    }
}

/// List evaluations, the newest first.
#[utoipa::path(get, path = "/suggesters/evaluations", tag = "suggesters", security(("bearer" = [])),
    params(PageParams),
    responses((status = OK, body = Page<Evaluation>)))]
async fn list(
    State(state): State<AppState>,
    Query(page): Query<PageParams>,
) -> Result<axum::Json<Page<Evaluation>>, Problem> {
    let before = id_cursor(page.cursor.as_deref())?;
    let rows = store::evaluations::list(&state.pool, before, page.limit() + 1).await?;
    let items: Result<Vec<_>, _> = rows.into_iter().map(Evaluation::try_from).collect();
    Ok(axum::Json(Page::from_rows(items?, page.limit(), |e| {
        e.id.to_string()
    })))
}

/// Compare versions of AI with what's in use, on the ledger's last months.
/// It runs in the background: one at a time.
#[utoipa::path(post, path = "/suggesters/evaluations", tag = "suggesters", security(("bearer" = [])),
    request_body = NewEvaluation,
    responses((status = CREATED, body = Evaluation),
              (status = CONFLICT, description = "One is running", body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn create(
    State(state): State<AppState>,
    Json(req): Json<NewEvaluation>,
) -> Result<(StatusCode, axum::Json<Evaluation>), Problem> {
    let months = req.months.unwrap_or(EVALUATION_MONTHS);
    if !(1..=EVALUATION_MOST_MONTHS).contains(&months) {
        return Err(Problem::invalid(format!(
            "months must be 1-{EVALUATION_MOST_MONTHS}"
        )));
    }
    let used = state.suggestions.local();
    let mut local: Vec<Option<&'static dyn Method>> = vec![used];
    match &req.local {
        None => local.extend(suggest_local_ai::METHODS.iter().map(|m| Some(*m))),
        Some(ids) => {
            for id in ids {
                let m = suggest_local_ai::method(id)
                    .ok_or_else(|| Problem::invalid(format!("local: there's no {id:?}")))?;
                local.push(Some(m));
            }
        }
    }
    let mut seen = Vec::new();
    local.retain(|m| {
        let id = m.map(Method::id);
        let new = !seen.contains(&id);
        seen.push(id);
        new
    });
    let mut questions = vec![IN_USE];
    for v in req.questions.as_deref().unwrap_or(&QUESTIONS) {
        if !QUESTIONS.contains(v) {
            return Err(Problem::invalid(format!(
                "questions: there's no version {v}"
            )));
        }
        if !questions.contains(v) {
            questions.push(*v);
        }
    }
    let service = state.suggestions.remote().cloned();
    if req.remote && service.is_none() {
        return Err(Problem::invalid("remote: remote AI isn't configured"));
    }

    let mut db = state.pool.acquire().await?;
    let history = Arc::new(history(&mut db).await?);
    let catalog = Arc::new(catalog(&mut db).await?);
    let latest = history
        .through()
        .ok_or_else(|| Problem::invalid("the ledger has no labeled transactions"))?;
    // The last one may not be whole.
    let mut periods = vec![Month::of(latest).previous()];
    while periods.len() < usize::from(months) {
        periods.push(periods[periods.len() - 1].previous());
    }
    periods.reverse();
    let row = store::evaluations::start(
        &mut *db,
        Uuid::now_v7(),
        periods[0].first_day(),
        i16::from(months),
        req.remote,
    )
    .await?
    .ok_or_else(|| Problem::conflict("an evaluation is running"))?;
    drop(db);

    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut r) = state.suggestions.running().lock() {
        *r = Some((row.id, stop.clone()));
    }
    let run = Arc::new(Run {
        local,
        questions,
        ask: req.remote,
        service: service.map(|r| {
            let mut watched = None;
            let remote = r.through(|inner| {
                let w = Arc::new(Watched {
                    inner,
                    ask: req.remote,
                    stop: stop.clone(),
                    requests: AtomicU32::new(0),
                    refused: AtomicU32::new(0),
                    failure: Mutex::default(),
                });
                watched = Some(w.clone());
                w
            });
            (remote, watched)
        }),
        history,
        catalog,
        stop,
    });
    tokio::spawn(run.all(state.pool.clone(), row.id, periods));
    Ok((StatusCode::CREATED, axum::Json(row.try_into()?)))
}

/// Delete an evaluation, stopping it if it's running.
#[utoipa::path(delete, path = "/suggesters/evaluations/{id}", tag = "suggesters", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn delete(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Problem> {
    if let Ok(r) = state.suggestions.running().lock()
        && let Some((running, stop)) = r.as_ref()
        && *running == id
    {
        stop.store(true, Ordering::Relaxed);
    }
    if store::evaluations::delete(&state.pool, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Problem::not_found())
    }
}

/// The decision model, counting what it's asked; or only counting.
struct Watched {
    inner: Arc<dyn Decide>,
    ask: bool,
    stop: Arc<AtomicBool>,
    requests: AtomicU32,
    refused: AtomicU32,
    /// Why nothing more can be asked.
    failure: Mutex<Option<String>>,
}

impl Decide for Watched {
    fn deployment(&self) -> &str {
        self.inner.deployment()
    }

    fn decide(&self, state: &serde_json::Value, questions: &[Question]) -> Result<Decision, Error> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(Error::Transport("the evaluation was stopped".to_owned()));
        }
        self.requests.fetch_add(1, Ordering::Relaxed);
        if !self.ask {
            return Ok(Decision {
                model: String::new(),
                answers: BTreeMap::new(),
            });
        }
        let answer = self.inner.decide(state, questions);
        match &answer {
            Ok(_) => {}
            Err(Error::Refused { .. }) => {
                self.refused.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                // What it says of a malformed answer may quote it.
                let why = match e {
                    Error::Malformed(_) => "its answer can't be read".to_owned(),
                    e => e.to_string(),
                };
                if let Ok(mut f) = self.failure.lock() {
                    f.get_or_insert(format!("remote AI: {why}"));
                }
            }
        }
        answer
    }
}

/// An evaluation's work.
struct Run {
    /// What's in use first.
    local: Vec<Option<&'static dyn Method>>,
    questions: Vec<u32>,
    /// Whether remote AI is asked, not only counted.
    ask: bool,
    service: Option<(Remote, Option<Arc<Watched>>)>,
    history: Arc<History>,
    catalog: Arc<Catalog>,
    stop: Arc<AtomicBool>,
}

type Version = (Option<String>, Option<u32>);

impl Run {
    async fn all(self: Arc<Self>, pool: PgPool, id: Uuid, periods: Vec<Month>) {
        let result = self.clone().months(&pool, id, periods).await;
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        if let Err(failure) = &result {
            tracing::warn!(failure, "an evaluation of AI failed");
        }
        if let Err(e) = store::evaluations::finish(&pool, id, result).await {
            tracing::error!(error = %e, "an evaluation of AI couldn't be saved");
        }
    }

    async fn months(
        self: Arc<Self>,
        pool: &PgPool,
        id: Uuid,
        periods: Vec<Month>,
    ) -> Result<serde_json::Value, String> {
        let mut totals: Vec<(Version, Tally)> = Vec::new();
        for m in periods {
            let this = self.clone();
            let outcomes = tokio::task::spawn_blocking(move || this.month(m))
                .await
                .map_err(|_| "an error in the server: its log says more".to_owned())??;
            if self.stop.load(Ordering::Relaxed) {
                return Err("it was stopped".to_owned());
            }
            for (i, (version, o)) in outcomes.iter().enumerate() {
                if totals.len() == i {
                    totals.push((version.clone(), Tally::default()));
                }
                totals[i].1.add(&outcomes[0].1, o);
            }
            store::evaluations::advance(pool, id)
                .await
                .map_err(|e| format!("the database: {e}"))?;
        }
        let watched = self.service.as_ref().and_then(|s| s.1.as_ref());
        let count = |n: fn(&Watched) -> &AtomicU32| watched.map(|w| n(w).load(Ordering::Relaxed));
        let result = EvaluationResult {
            transactions: totals.first().map_or(0, |t| t.1.transactions),
            versions: (0..)
                .zip(totals)
                .map(|(i, (version, t))| evaluated(version, i == 0, &t))
                .collect(),
            requests: count(|w| &w.requests),
            refused: count(|w| &w.refused).unwrap_or(0),
        };
        serde_json::to_value(result).map_err(|e| e.to_string())
    }

    /// What each version says of a month.
    fn month(&self, m: Month) -> Result<Vec<(Version, Outcomes)>, String> {
        let past = self.history.before(m.first_day());
        let of = |levels: &[&dyn Suggester]| {
            evaluation::outcomes(levels, &self.history, m.first_day(), m.next().first_day())
        };
        let mut out = Vec::new();
        for method in &self.local {
            let id = method.map(Method::id);
            let local: Option<Arc<dyn Suggester>> =
                method.map(|m| Arc::from(m.train(&past, m.learn(&past).as_ref())));
            if !self.ask {
                let levels: Vec<&dyn Suggester> = local.as_deref().into_iter().collect();
                out.push(((id.clone(), None), of(&levels)));
            }
            let Some((remote, watched)) = &self.service else {
                continue;
            };
            for q in &self.questions {
                let remote = remote.level(&past, &self.catalog, local.clone(), *q);
                let levels: Vec<&dyn Suggester> = local
                    .as_deref()
                    .into_iter()
                    .chain([&remote as &dyn Suggester])
                    .collect();
                let outcomes = of(&levels);
                if self.stop.load(Ordering::Relaxed) {
                    return Err("it was stopped".to_owned());
                }
                if let Some(f) = watched
                    .as_ref()
                    .and_then(|w| w.failure.lock().ok()?.clone())
                {
                    return Err(f);
                }
                if self.ask {
                    out.push(((id.clone(), Some(*q)), outcomes));
                }
            }
        }
        Ok(out)
    }
}

fn evaluated((local, questions): Version, in_use: bool, t: &Tally) -> EvaluatedVersion {
    let label = |label: &str, c: &Counts| EvaluatedLabel {
        label: label.to_owned(),
        asked: c.asked,
        right: c.right,
        sure: c.sure,
        sure_right: c.sure_right,
        gained: c.gained,
        lost: c.lost,
    };
    EvaluatedVersion {
        local,
        questions,
        in_use,
        labels: t
            .labels
            .iter()
            .map(|(l, c)| label(l.as_str(), c))
            .chain([label("account", &t.accounts)])
            .collect(),
        all_right: t.all_right,
        all_sure: t.all_sure,
        all_sure_right: t.all_sure_right,
        bins: (0u16..)
            .zip(t.bins)
            .map(|(i, (guesses, right))| Bin {
                from: i * 100,
                guesses,
                right,
            })
            .collect(),
    }
}
