//! Operations that can take a while, with how far they got. They're about the
//! app, not the ledger: not in the audit log.

use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

/// How long one is kept.
const RETENTION_HOURS: i32 = 24;

#[derive(Debug, Clone)]
pub struct JobRow {
    pub id: Uuid,
    pub kind: String,
    pub subject: Option<String>,
    pub version: Option<i64>,
    pub file_name: Option<String>,
    pub created_at: OffsetDateTime,
    pub phase: Option<String>,
    pub done: i32,
    pub total: i32,
    pub part: Option<i32>,
    pub parts: Option<i32>,
    /// None while it runs.
    pub status: Option<i16>,
    pub etag: Option<String>,
    pub body: Option<serde_json::Value>,
}

/// One to start.
#[derive(Debug, Clone)]
pub struct NewJob<'a> {
    pub id: Uuid,
    /// The same for the same request.
    pub request: &'a str,
    pub kind: &'a str,
    pub subject: Option<&'a str>,
    pub version: Option<i64>,
    pub file_name: Option<&'a str>,
}

/// Starts one, unless the same is running: whether it did.
pub async fn start(db: impl PgExecutor<'_>, j: &NewJob<'_>) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "INSERT INTO job (id, request, kind, subject, version, file_name)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (request) WHERE finished_at IS NULL DO NOTHING",
        j.id,
        j.request,
        j.kind,
        j.subject,
        j.version,
        j.file_name,
    )
    .execute(db)
    .await?;
    Ok(r.rows_affected() > 0)
}

/// The one running for a request.
pub async fn running(db: impl PgExecutor<'_>, request: &str) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM job WHERE request = $1 AND finished_at IS NULL",
        request
    )
    .fetch_optional(db)
    .await
}

/// How far one got.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub phase: Option<&'static str>,
    pub done: i32,
    pub total: i32,
    pub part: Option<i32>,
    pub parts: Option<i32>,
}

pub async fn advance(db: impl PgExecutor<'_>, id: Uuid, p: &Progress) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE job SET phase = $2, done = $3, total = $4, part = $5, parts = $6 WHERE id = $1",
        id,
        p.phase,
        p.done,
        p.total,
        p.part,
        p.parts,
    )
    .execute(db)
    .await
    .map(drop)
}

pub async fn finish(
    db: impl PgExecutor<'_>,
    id: Uuid,
    status: i16,
    etag: Option<&str>,
    body: Option<&serde_json::Value>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE job SET finished_at = now(), status = $2, etag = $3, body = $4 WHERE id = $1",
        id,
        status,
        etag,
        body,
    )
    .execute(db)
    .await
    .map(drop)
}

/// Ends what was running when the server stopped, with this answer.
pub async fn interrupted(
    db: impl PgExecutor<'_>,
    status: i16,
    body: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE job SET finished_at = now(), status = $1, body = $2 WHERE finished_at IS NULL",
        status,
        body,
    )
    .execute(db)
    .await
    .map(drop)
}

pub async fn get(db: impl PgExecutor<'_>, id: Uuid) -> Result<Option<JobRow>, sqlx::Error> {
    sqlx::query_as!(
        JobRow,
        "SELECT id, kind, subject, version, file_name, created_at, phase, done, total, part,
                parts, status, etag, body
         FROM job WHERE id = $1",
        id
    )
    .fetch_optional(db)
    .await
}

/// Newest first: those still running, or about `subject`, or both.
pub async fn list(
    db: impl PgExecutor<'_>,
    running: bool,
    subject: Option<&str>,
    limit: i64,
) -> Result<Vec<JobRow>, sqlx::Error> {
    sqlx::query_as!(
        JobRow,
        "SELECT id, kind, subject, version, file_name, created_at, phase, done, total, part,
                parts, status, etag, body
         FROM job
         WHERE (finished_at IS NULL OR NOT $1) AND ($2::text IS NULL OR subject = $2)
         ORDER BY id DESC LIMIT $3",
        running,
        subject,
        limit
    )
    .fetch_all(db)
    .await
}

/// Deletes the old ones. Called when one starts, since nothing runs on a
/// timer.
pub async fn prune(db: impl PgExecutor<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM job WHERE finished_at <= now() - make_interval(hours => $1)",
        RETENTION_HOURS
    )
    .execute(db)
    .await
    .map(drop)
}
