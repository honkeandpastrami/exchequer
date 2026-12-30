//! Comparisons of versions of AI. They're about the app, not the ledger: not
//! in the audit log.

use sqlx::PgExecutor;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct EvaluationRow {
    pub id: Uuid,
    pub created_at: OffsetDateTime,
    pub first_month: Date,
    pub months: i16,
    pub remote: bool,
    pub state: String,
    pub months_done: i16,
    pub failure: Option<String>,
    pub result: Option<serde_json::Value>,
}

/// Starts one; none if one is running.
pub async fn start(
    db: impl PgExecutor<'_>,
    id: Uuid,
    first_month: Date,
    months: i16,
    remote: bool,
) -> Result<Option<EvaluationRow>, sqlx::Error> {
    sqlx::query_as!(
        EvaluationRow,
        "INSERT INTO ai_evaluation (id, first_month, months, remote) VALUES ($1, $2, $3, $4)
         ON CONFLICT (state) WHERE state = 'running' DO NOTHING
         RETURNING *",
        id,
        first_month,
        months,
        remote
    )
    .fetch_optional(db)
    .await
}

/// Another month is done.
pub async fn advance(db: impl PgExecutor<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE ai_evaluation SET months_done = months_done + 1 WHERE id = $1",
        id
    )
    .execute(db)
    .await
    .map(drop)
}

pub async fn finish(
    db: impl PgExecutor<'_>,
    id: Uuid,
    result: Result<serde_json::Value, String>,
) -> Result<(), sqlx::Error> {
    let (state, result, failure) = match result {
        Ok(r) => ("done", Some(r), None),
        Err(e) => ("failed", None, Some(e)),
    };
    sqlx::query!(
        "UPDATE ai_evaluation SET state = $2, result = $3, failure = $4 WHERE id = $1",
        id,
        state,
        result,
        failure
    )
    .execute(db)
    .await
    .map(drop)
}

/// Fails what was running when the server stopped.
pub async fn interrupted(db: impl PgExecutor<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE ai_evaluation SET state = 'failed', failure = 'the server restarted'
         WHERE state = 'running'"
    )
    .execute(db)
    .await
    .map(drop)
}

/// Newest first, those before `before`.
pub async fn list(
    db: impl PgExecutor<'_>,
    before: Option<Uuid>,
    limit: i64,
) -> Result<Vec<EvaluationRow>, sqlx::Error> {
    sqlx::query_as!(
        EvaluationRow,
        "SELECT * FROM ai_evaluation WHERE $1::uuid IS NULL OR id < $1 ORDER BY id DESC LIMIT $2",
        before,
        limit
    )
    .fetch_all(db)
    .await
}

/// Whether there was one.
pub async fn delete(db: impl PgExecutor<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!("DELETE FROM ai_evaluation WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(r.rows_affected() > 0)
}
