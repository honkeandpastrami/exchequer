//! Conventions shared by every resource: optimistic concurrency
//! with ETag/If-Match, cursor pagination, and idempotency keys on POST.

use axum::body::{Body, to_bytes};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use store::idempotency::Stored;
use utoipa::{IntoParams, ToSchema};

use crate::AppState;
use crate::auth::{Principal, hex};
use crate::problem::Problem;

// ---------------------------------------------------------------- ETag ----

/// The `ETag` header for an entity at `version`.
pub fn etag(version: i64) -> [(HeaderName, HeaderValue); 1] {
    let value = HeaderValue::from_str(&format!("\"{version}\"")).expect("digits are valid");
    [(header::ETAG, value)]
}

/// The version a client read, from `If-Match`. Required on every edit, so two
/// people editing the same thing can't silently overwrite each other.
pub struct IfMatch(pub i64);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Problem> {
        let value = parts.headers.get(header::IF_MATCH).ok_or_else(|| {
            Problem::new(
                StatusCode::PRECONDITION_REQUIRED,
                "if-match-required",
                "If-Match required",
            )
            .detail("send the ETag from your last read in If-Match")
        })?;
        value
            .to_str()
            .ok()
            .and_then(version)
            .map(Self)
            .ok_or_else(|| Problem::invalid("If-Match must be an ETag from this API"))
    }
}

/// The version a client read, from `If-None-Match`, if it sent one: when
/// it's still current, a read answers 304.
pub struct IfNoneMatch(pub Option<i64>);

impl<S: Send + Sync> FromRequestParts<S> for IfNoneMatch {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Problem> {
        let value = parts.headers.get(header::IF_NONE_MATCH);
        Ok(Self(value.and_then(|v| version(v.to_str().ok()?))))
    }
}

/// The version an ETag of ours stands for.
pub(crate) fn version(etag: &str) -> Option<i64> {
    let digits = etag.trim().trim_start_matches("W/").trim_matches('"');
    digits.parse().ok()
}

impl Problem {
    /// Someone else edited the entity since the client read it.
    pub fn stale() -> Self {
        Self::new(
            StatusCode::PRECONDITION_FAILED,
            "stale",
            "Changed since you read it",
        )
        .detail("read it again and reapply your change")
    }
}

// ---------------------------------------------------------- Pagination ----

const DEFAULT_LIMIT: u32 = 100;
const MAX_LIMIT: u32 = 500;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageParams {
    /// Items per page (default 100, max 500).
    pub limit: Option<u32>,
    /// `next_cursor` from the previous page. Opaque.
    pub cursor: Option<String>,
}

impl PageParams {
    pub fn limit(&self) -> i64 {
        i64::from(self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT))
    }
}

/// One page of results.
#[derive(Serialize, ToSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass as `cursor` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    /// Builds a page from `limit + 1` fetched rows: the extra row only tells
    /// whether there's a next page. `cursor` gives the cursor after an item.
    pub fn from_rows(mut rows: Vec<T>, limit: i64, cursor: impl Fn(&T) -> String) -> Self {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next_cursor = if more { rows.last().map(cursor) } else { None };
        Self {
            items: rows,
            next_cursor,
        }
    }
}

// --------------------------------------------------------- Idempotency ----

/// The largest request a key covers: an imported file.
const MAX_BODY: usize = crate::staging::MAX_FILE;

/// How long an identical request waits for the first one to finish before it
/// gets a 409 and should retry.
const WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);

/// Middleware: a POST with an `Idempotency-Key` header runs once; retries
/// with the same key and the same request get the stored response back, and
/// one that arrives while the first is still running waits for it. The same
/// key with a different request is an error. Keys are per token and
/// remembered for 24 hours.
pub async fn idempotency(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, Problem> {
    let key = req
        .headers()
        .get("idempotency-key")
        .map(|v| v.to_str().map(str::to_owned));
    let principal = req.extensions().get::<Principal>().copied();
    let (Some(key), Method::POST, Some(Principal { token, .. })) =
        (key, req.method().clone(), principal)
    else {
        return Ok(next.run(req).await);
    };
    let key = key
        .ok()
        .filter(|k| (1..=255).contains(&k.len()))
        .ok_or_else(|| {
            Problem::invalid("Idempotency-Key must be 1-255 visible ASCII characters")
        })?;

    let (parts, body) = req.into_parts();
    let bytes = to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| Problem::invalid("request body too large"))?;
    let mut hasher = Sha256::new();
    hasher.update(parts.uri.path().as_bytes());
    hasher.update(b"\n");
    hasher.update(&bytes);
    let request_hash = hex(&hasher.finalize());

    let waiting_since = Instant::now();
    while !store::idempotency::claim(&state.pool, token, &key, &request_hash).await? {
        let Some(stored) = store::idempotency::find(&state.pool, token, &key).await? else {
            // Released or expired since the claim failed: claim it again.
            continue;
        };
        if stored.request_hash != request_hash {
            return Err(Problem::invalid(
                "this Idempotency-Key was already used for a different request",
            ));
        }
        if stored.status.is_some() {
            return Ok(replay(&stored));
        }
        if waiting_since.elapsed() > WAIT {
            return Err(Problem::conflict(
                "a request with this Idempotency-Key is still running; retry later",
            ));
        }
        tokio::time::sleep(POLL).await;
    }

    // The request runs, and its response is stored, even if the client goes
    // away meanwhile: otherwise the claim would outlive it and block retries.
    let req = Request::from_parts(parts, Body::from(bytes));
    let pool = state.pool.clone();
    let run = tokio::spawn(crate::jobs::carried(async move {
        let res = next.run(req).await;
        let stored = store_response(&pool, token, &key, res).await;
        if stored.is_err() {
            store::idempotency::release(&pool, token, &key).await?;
        }
        stored
    }));
    run.await.map_err(|_| Problem::internal())?
}

/// Stores a response for its key, unless it is a server error: the retry of
/// one of those runs again.
async fn store_response(
    pool: &sqlx::PgPool,
    token: ledger::TokenId,
    key: &str,
    res: Response,
) -> Result<Response, Problem> {
    if res.status().is_server_error() {
        store::idempotency::release(pool, token, key).await?;
        return Ok(res);
    }
    let (res_parts, res_body) = res.into_parts();
    let res_bytes = to_bytes(res_body, MAX_BODY)
        .await
        .map_err(|_| Problem::internal())?;
    let body = if res_bytes.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&res_bytes).map_err(|_| Problem::internal())?)
    };
    let status = i16::try_from(res_parts.status.as_u16()).map_err(|_| Problem::internal())?;
    store::idempotency::finish(pool, token, key, status, body.as_ref()).await?;
    store::idempotency::prune(pool).await?;
    Ok(Response::from_parts(res_parts, Body::from(res_bytes)))
}

fn replay(stored: &Stored) -> Response {
    let status = stored
        .status
        .and_then(|s| u16::try_from(s).ok())
        .and_then(|s| StatusCode::from_u16(s).ok())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut res = match &stored.body {
        Some(body) => (status, axum::Json(body)).into_response(),
        None => status.into_response(),
    };
    if status.is_client_error() {
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
    }
    res.headers_mut()
        .insert("idempotency-replayed", HeaderValue::from_static("true"));
    res
}
