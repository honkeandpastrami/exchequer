//! Operations that can take a while ([`slow`] names them) run as jobs: saved
//! in the database with how far they got, and going on if the client goes
//! away. Asked for again while it runs, it's the same job. An operation that
//! gets slower with more items belongs here, and says how far it is with
//! [`phase`] and [`step`], unless it can run in the background.
//!
//! A client that sends `Prefer: respond-async, wait=<seconds>` is answered
//! 202 with the job if it isn't done by then; others wait for the answer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use store::jobs::{JobRow, NewJob, Progress};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::conventions::version;
use crate::problem::{Path, Problem, Query};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(get, stop))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Commit,
    CommitReady,
    Undo,
    Upload,
    /// Checking a set for updates.
    Refresh,
    /// Changing the account of a set's statement.
    Account,
    /// Comparing versions of AI.
    Evaluation,
    /// Fetching prices.
    Prices,
}

impl JobKind {
    const ALL: [Self; 8] = [
        Self::Commit,
        Self::CommitReady,
        Self::Undo,
        Self::Upload,
        Self::Refresh,
        Self::Account,
        Self::Evaluation,
        Self::Prices,
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::CommitReady => "commit_ready",
            Self::Undo => "undo",
            Self::Upload => "upload",
            Self::Refresh => "refresh",
            Self::Account => "account",
            Self::Evaluation => "evaluation",
            Self::Prices => "prices",
        }
    }

    /// Whether it looks at [`stopped`] on the way.
    const fn stops(self) -> bool {
        matches!(self, Self::Evaluation)
    }
}

/// The operations that run as jobs, and what each is about.
fn slow<'a>(method: &Method, path: &'a str) -> Option<(JobKind, Option<&'a str>)> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    Some(match (method.as_str(), parts.as_slice()) {
        ("POST", ["staging", "files"]) => (JobKind::Upload, None),
        ("POST", ["staging", "commit-ready"]) => (JobKind::CommitReady, None),
        ("POST", ["staging", set, "commit"]) => (JobKind::Commit, Some(set)),
        ("POST", ["staging", set, "refresh"]) => (JobKind::Refresh, Some(set)),
        ("PATCH", ["staging", set, "statements", _]) => (JobKind::Account, Some(set)),
        ("POST", ["suggesters", "evaluations"]) => (JobKind::Evaluation, None),
        ("POST", ["prices", "refresh"]) => (JobKind::Prices, None),
        ("POST", ["history", operation, "undo"]) => (JobKind::Undo, Some(operation)),
        _ => return None,
    })
}

/// What a job is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobPhase {
    /// Checking the set.
    Checking,
    /// Adding its rows to the books.
    Rows,
    /// Making its other changes.
    Changes,
    /// Matching past payments to its new recurring items.
    Payments,
    /// Working out the other staged files.
    Staged,
    /// Suggesting labels, by local AI.
    Suggesting,
    /// Asking remote AI.
    Asking,
    /// Putting back what a set changed.
    Undoing,
    /// Evaluating a month.
    Months,
    /// Fetching a commodity's prices.
    Prices,
}

impl JobPhase {
    const ALL: [Self; 10] = [
        Self::Checking,
        Self::Rows,
        Self::Changes,
        Self::Payments,
        Self::Staged,
        Self::Suggesting,
        Self::Asking,
        Self::Undoing,
        Self::Months,
        Self::Prices,
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Rows => "rows",
            Self::Changes => "changes",
            Self::Payments => "payments",
            Self::Staged => "staged",
            Self::Suggesting => "suggesting",
            Self::Asking => "asking",
            Self::Undoing => "undoing",
            Self::Months => "months",
            Self::Prices => "prices",
        }
    }
}

/// An operation that can take a while: how far it is, or its answer.
#[derive(Debug, Serialize, ToSchema)]
pub struct Job {
    id: Uuid,
    kind: JobKind,
    /// The ID of the set, or of the operation undone.
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    /// The set's version it was asked of: its ETag.
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// The file uploaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<JobPhase>,
    /// Of this phase, how much is done, of how much; 0 of 0 if there's
    /// nothing to count.
    done: i32,
    total: i32,
    /// Which set it's at, of how many.
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parts: Option<i32>,
    /// Whether it can be stopped.
    stops: bool,
    /// Once it's done.
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<JobAnswer>,
}

/// What the request would have been answered.
#[derive(Debug, Serialize, ToSchema)]
pub struct JobAnswer {
    status: i16,
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    body: Option<serde_json::Value>,
}

impl TryFrom<JobRow> for Job {
    type Error = Problem;

    fn try_from(r: JobRow) -> Result<Self, Problem> {
        let kind = JobKind::ALL
            .into_iter()
            .find(|k| k.as_str() == r.kind)
            .ok_or_else(Problem::internal)?;
        Ok(Self {
            id: r.id,
            kind,
            stops: kind.stops() && r.status.is_none(),
            subject: r.subject,
            version: r.version.map(|v| format!("\"{v}\"")),
            file_name: r.file_name,
            created_at: r.created_at,
            phase: JobPhase::ALL
                .into_iter()
                .find(|p| Some(p.as_str()) == r.phase.as_deref()),
            done: r.done,
            total: r.total,
            part: r.part,
            parts: r.parts,
            answer: r.status.map(|status| JobAnswer {
                status,
                etag: r.etag,
                body: r.body,
            }),
        })
    }
}

// ------------------------------------------------------------ Progress ----

/// Progress is saved at most this often.
const EVERY: Duration = Duration::from_millis(300);

struct Reporter {
    pool: PgPool,
    id: Uuid,
    now: Mutex<(Progress, Option<Instant>)>,
    stopped: Arc<AtomicBool>,
}

/// How to stop those running that can be.
static STOPS: LazyLock<Mutex<HashMap<Uuid, Arc<AtomicBool>>>> = LazyLock::new(Mutex::default);

fn stops() -> std::sync::MutexGuard<'static, HashMap<Uuid, Arc<AtomicBool>>> {
    STOPS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Turns true once the job running is to stop.
pub(crate) fn stopped() -> Arc<AtomicBool> {
    JOB.try_with(|j| j.stopped.clone()).unwrap_or_default()
}

tokio::task_local! {
    static JOB: Arc<Reporter>;
}

impl Reporter {
    /// Notes progress, and saves it if it's time, or `at_once`. Not saving
    /// it doesn't stop the job.
    async fn note(&self, at_once: bool, change: impl FnOnce(&mut Progress)) {
        let progress = {
            let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
            change(&mut now.0);
            if !at_once && now.1.is_some_and(|at| at.elapsed() < EVERY) {
                return;
            }
            now.1 = Some(Instant::now());
            now.0.clone()
        };
        if let Err(e) = store::jobs::advance(&self.pool, self.id, &progress).await {
            tracing::warn!(error = %e, "a job's progress couldn't be saved");
        }
    }
}

/// The same work, for the job running even in another task.
pub(crate) fn carried<F: Future>(work: F) -> impl Future<Output = F::Output> {
    let job = JOB.try_with(Arc::clone).ok();
    async move {
        match job {
            Some(job) => JOB.scope(job, work).await,
            None => work.await,
        }
    }
}

async fn note(at_once: bool, change: impl FnOnce(&mut Progress)) {
    if let Ok(job) = JOB.try_with(Arc::clone) {
        job.note(at_once, change).await;
    }
}

/// The job running, if there's one, does this now: `total` of them, or 0 if
/// there's nothing to count.
pub(crate) async fn phase(phase: JobPhase, total: usize) {
    note(true, |p| {
        p.phase = Some(phase.as_str());
        p.done = 0;
        p.total = i32::try_from(total).unwrap_or(i32::MAX);
    })
    .await;
}

/// So many more of them are done.
pub(crate) async fn step(n: usize) {
    note(false, |p| {
        p.done = p
            .done
            .saturating_add(i32::try_from(n).unwrap_or(i32::MAX))
            .min(p.total);
    })
    .await;
}

/// It's at this set, of so many.
pub(crate) async fn part(part: usize, parts: usize) {
    note(true, |p| {
        p.phase = None;
        (p.done, p.total) = (0, 0);
        p.part = i32::try_from(part).ok();
        p.parts = i32::try_from(parts).ok();
    })
    .await;
}

// ------------------------------------------------------------- Running ----

const MAX_BODY: usize = crate::staging::MAX_FILE;
const POLL: Duration = Duration::from_millis(200);
/// Under a proxy's usual minute.
const MOST_WAIT: u64 = 50;

/// How long a client that can come back for the answer waits for it; none:
/// until there's one.
fn waits(headers: &HeaderMap) -> Option<Duration> {
    let prefer: Vec<&str> = headers
        .get_all("prefer")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();
    prefer.contains(&"respond-async").then(|| {
        let secs = prefer
            .iter()
            .find_map(|p| p.strip_prefix("wait=")?.parse().ok())
            .unwrap_or(0);
        Duration::from_secs(secs.min(MOST_WAIT))
    })
}

/// Middleware: runs the slow operations as jobs.
pub async fn run(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, Problem> {
    let Some((kind, subject)) = slow(req.method(), req.uri().path()) else {
        return Ok(next.run(req).await);
    };
    let subject = subject.map(str::to_owned);
    let wait = waits(req.headers());
    let version = req
        .headers()
        .get(header::IF_MATCH)
        .and_then(|v| version(v.to_str().ok()?));
    let file_name = axum::extract::Query::<Upload>::try_from_uri(req.uri())
        .ok()
        .and_then(|q| q.0.file_name)
        .filter(|_| kind == JobKind::Upload);
    let (parts, body) = req.into_parts();
    let bytes = to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| Problem::new(StatusCode::PAYLOAD_TOO_LARGE, "too-large", "Too large"))?;
    let mut hash = Sha256::new();
    hash.update(format!("{} {}\n{version:?}\n", parts.method, parts.uri));
    hash.update(&bytes);
    let request: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let pool = state.pool.clone();
    store::jobs::prune(&pool).await?;
    let id = Uuid::now_v7();
    let new = NewJob {
        id,
        request: &request,
        kind: kind.as_str(),
        subject: subject.as_deref(),
        version,
        file_name: file_name.as_deref(),
    };
    while !store::jobs::start(&pool, &new).await? {
        // It may have ended since: then it's started after all.
        if let Some(running) = store::jobs::running(&pool, &request).await? {
            return follow(&pool, running, wait).await;
        }
    }
    let req = Request::from_parts(parts, Body::from(bytes));
    let job = Arc::new(Reporter {
        pool: pool.clone(),
        id,
        now: Mutex::default(),
        stopped: Arc::default(),
    });
    if kind.stops() {
        stops().insert(id, job.stopped.clone());
    }
    // It goes on, and its answer is saved, whether or not the client waits.
    let mut running = tokio::spawn(async move {
        let done = tokio::spawn(JOB.scope(job, next.run(req)));
        let res = done
            .await
            .unwrap_or_else(|_| Problem::internal().into_response());
        stops().remove(&id);
        save(&pool, id, res).await
    });
    let done = match wait {
        None => running.await,
        Some(wait) => match tokio::time::timeout(wait, &mut running).await {
            Ok(done) => done,
            Err(_) => return accepted(&state.pool, id).await,
        },
    };
    done.map_err(|_| Problem::internal())?
}

/// What names an upload.
#[derive(Deserialize)]
struct Upload {
    file_name: Option<String>,
}

/// Saves a job's answer.
async fn save(pool: &PgPool, id: Uuid, res: Response) -> Result<Response, Problem> {
    let (parts, body) = res.into_parts();
    let bytes = to_bytes(body, usize::MAX).await.unwrap_or_default();
    let status = i16::try_from(parts.status.as_u16()).map_err(|_| Problem::internal())?;
    let etag = parts
        .headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok());
    let body = serde_json::from_slice(&bytes).ok();
    store::jobs::finish(pool, id, status, etag, body.as_ref()).await?;
    Ok(Response::from_parts(parts, Body::from(bytes)))
}

/// The answer to a request whose job was started by another one.
async fn follow(pool: &PgPool, id: Uuid, wait: Option<Duration>) -> Result<Response, Problem> {
    let since = Instant::now();
    loop {
        let job = store::jobs::get(pool, id)
            .await?
            .ok_or_else(Problem::internal)?;
        if let Some(status) = job.status {
            return Ok(answer(status, job.etag.as_deref(), job.body));
        }
        if wait.is_some_and(|w| since.elapsed() >= w) {
            return accepted(pool, id).await;
        }
        tokio::time::sleep(POLL).await;
    }
}

fn answer(status: i16, etag: Option<&str>, body: Option<serde_json::Value>) -> Response {
    let status = u16::try_from(status)
        .ok()
        .and_then(|s| StatusCode::from_u16(s).ok())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut res = match body {
        Some(b) => (status, axum::Json(b)).into_response(),
        None => status.into_response(),
    };
    if !status.is_success() {
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
    }
    if let Some(etag) = etag.and_then(|e| HeaderValue::from_str(e).ok()) {
        res.headers_mut().insert(header::ETAG, etag);
    }
    res
}

async fn accepted(pool: &PgPool, id: Uuid) -> Result<Response, Problem> {
    let row = store::jobs::get(pool, id)
        .await?
        .ok_or_else(Problem::internal)?;
    let mut res = (StatusCode::ACCEPTED, axum::Json(Job::try_from(row)?)).into_response();
    if let Ok(at) = format!("/api/v1/jobs/{id}").parse() {
        res.headers_mut().insert(header::LOCATION, at);
    }
    Ok(res)
}

/// When the server starts: what was running isn't.
pub async fn interrupted(pool: &PgPool) {
    let why = Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "interrupted",
        "The server restarted before this finished",
    );
    let status = i16::try_from(why.status).unwrap_or(500);
    let body = serde_json::json!(why);
    if let Err(e) = store::jobs::interrupted(pool, status, &body).await {
        tracing::error!(error = %e, "jobs couldn't be updated");
    }
}

// ------------------------------------------------------------ Handlers ----

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct JobParams {
    /// Only those still running.
    #[serde(default)]
    running: bool,
    /// Only those about this set, or the undoing of this operation.
    subject: Option<String>,
}

/// The most listed.
const LISTED: i64 = 50;

/// The latest jobs, newest first. Committing, undoing, uploading a bank file,
/// checking a set for updates and changing a statement's account run as jobs,
/// kept for a day. With `Prefer: respond-async, wait=<seconds>`, those are
/// answered 202 with the job if they take longer; it holds the answer once
/// there's one.
#[utoipa::path(get, path = "/jobs", tag = "jobs", security(("bearer" = [])),
    params(JobParams),
    responses((status = OK, body = Vec<Job>)))]
async fn list(
    State(state): State<AppState>,
    Query(p): Query<JobParams>,
) -> Result<axum::Json<Vec<Job>>, Problem> {
    let rows = store::jobs::list(&state.pool, p.running, p.subject.as_deref(), LISTED).await?;
    let jobs = rows
        .into_iter()
        .map(Job::try_from)
        .collect::<Result<_, _>>()?;
    Ok(axum::Json(jobs))
}

/// How far a job is, or its answer.
#[utoipa::path(get, path = "/jobs/{id}", tag = "jobs", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = Job),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Job>, Problem> {
    let row = store::jobs::get(&state.pool, id)
        .await?
        .ok_or_else(Problem::not_found)?;
    Ok(axum::Json(row.try_into()?))
}

/// Stop a job that can be stopped: an evaluation. Its answer says so.
#[utoipa::path(delete, path = "/jobs/{id}", tag = "jobs", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, description = "None running that can be stopped", body = Problem, content_type = "application/problem+json")))]
async fn stop(Path(id): Path<Uuid>) -> Result<StatusCode, Problem> {
    let stops = stops();
    let stopped = stops.get(&id).ok_or_else(Problem::not_found)?;
    stopped.store(true, Ordering::Relaxed);
    Ok(StatusCode::NO_CONTENT)
}
