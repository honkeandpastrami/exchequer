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
    pub result: serde_json::Value,
}

pub async fn add(
    db: impl PgExecutor<'_>,
    id: Uuid,
    first_month: Date,
    months: i16,
    remote: bool,
    result: serde_json::Value,
) -> Result<EvaluationRow, sqlx::Error> {
    sqlx::query_as!(
        EvaluationRow,
        "INSERT INTO ai_evaluation (id, first_month, months, remote, result)
         VALUES ($1, $2, $3, $4, $5) RETURNING *",
        id,
        first_month,
        months,
        remote,
        result
    )
    .fetch_one(db)
    .await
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
