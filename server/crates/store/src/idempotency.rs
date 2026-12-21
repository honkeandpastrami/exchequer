//! Stored responses for idempotency keys (design §5): a client that retries a
//! POST with the same `Idempotency-Key` gets the original response back
//! instead of creating something twice.
//!
//! A request claims its key before it runs and stores its response after, so
//! an identical request that arrives in between finds the claim and waits.

use ledger::TokenId;
use sqlx::PgExecutor;

/// How long a key is remembered.
pub const RETENTION_HOURS: i32 = 24;

/// A claim older than this without a response was left by a server that
/// stopped mid-request: the next request with its key runs instead.
pub const ABANDONED_MINUTES: i32 = 10;

pub struct Stored {
    pub request_hash: String,
    /// None while the request that claimed the key is still running.
    pub status: Option<i16>,
    pub body: Option<serde_json::Value>,
}

pub async fn find(
    db: impl PgExecutor<'_>,
    token: TokenId,
    key: &str,
) -> Result<Option<Stored>, sqlx::Error> {
    sqlx::query_as!(
        Stored,
        r#"SELECT request_hash, response_status AS status, response_body AS body
           FROM idempotency_key
           WHERE token_id = $1 AND key = $2
             AND created_at > now() - make_interval(hours => $3)"#,
        token.as_uuid(),
        key,
        RETENTION_HOURS,
    )
    .fetch_optional(db)
    .await
}

/// Claims a key for a request about to run. False if another request holds
/// it: one still running, or one whose response is stored.
pub async fn claim(
    db: impl PgExecutor<'_>,
    token: TokenId,
    key: &str,
    request_hash: &str,
) -> Result<bool, sqlx::Error> {
    let claimed = sqlx::query_scalar!(
        r#"INSERT INTO idempotency_key (token_id, key, request_hash)
           VALUES ($1, $2, $3)
           ON CONFLICT (token_id, key) DO UPDATE
               SET request_hash = excluded.request_hash,
                   response_status = NULL,
                   response_body = NULL,
                   created_at = now()
               WHERE idempotency_key.created_at <= now() - make_interval(hours => $4)
                  OR (idempotency_key.response_status IS NULL
                      AND idempotency_key.created_at <= now() - make_interval(mins => $5))
           RETURNING 1 AS "one!""#,
        token.as_uuid(),
        key,
        request_hash,
        RETENTION_HOURS,
        ABANDONED_MINUTES,
    )
    .fetch_optional(db)
    .await?;
    Ok(claimed.is_some())
}

/// Stores the response of the request that claimed the key.
pub async fn finish(
    db: impl PgExecutor<'_>,
    token: TokenId,
    key: &str,
    status: i16,
    body: Option<&serde_json::Value>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE idempotency_key
         SET response_status = $3, response_body = $4, created_at = now()
         WHERE token_id = $1 AND key = $2",
        token.as_uuid(),
        key,
        status,
        body,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Gives a claim up without a response (the request failed), so a retry runs.
pub async fn release(
    db: impl PgExecutor<'_>,
    token: TokenId,
    key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM idempotency_key
         WHERE token_id = $1 AND key = $2 AND response_status IS NULL",
        token.as_uuid(),
        key,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes expired keys. Called when saving, since nothing runs on a timer.
pub async fn prune(db: impl PgExecutor<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM idempotency_key WHERE created_at <= now() - make_interval(hours => $1)",
        RETENTION_HOURS,
    )
    .execute(db)
    .await?;
    Ok(())
}
