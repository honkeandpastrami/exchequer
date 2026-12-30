//! What a local AI method learned, kept until it learns again. It says nothing
//! the ledger doesn't, so it isn't in the audit log.

use sqlx::PgExecutor;

/// The history it's from, if it has learned.
pub async fn snapshot(
    db: impl PgExecutor<'_>,
    method: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!("SELECT snapshot FROM learned WHERE method = $1", method)
        .fetch_optional(db)
        .await
}

pub async fn model(
    db: impl PgExecutor<'_>,
    method: &str,
) -> Result<Option<serde_json::Value>, sqlx::Error> {
    sqlx::query_scalar!("SELECT model FROM learned WHERE method = $1", method)
        .fetch_optional(db)
        .await
}

pub async fn save(
    db: impl PgExecutor<'_>,
    method: &str,
    snapshot: &str,
    model: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO learned (method, snapshot, model) VALUES ($1, $2, $3)
         ON CONFLICT (method) DO UPDATE
         SET snapshot = excluded.snapshot, model = excluded.model, learned_at = now()",
        method,
        snapshot,
        model
    )
    .execute(db)
    .await?;
    Ok(())
}
