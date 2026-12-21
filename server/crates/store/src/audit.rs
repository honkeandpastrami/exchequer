//! The append-only audit log: who changed what (design §3.1). Each entry
//! keeps the entity before and after the change, so it's also each entity's
//! history: a transaction's earlier versions are restored from it.

use ledger::TokenId;
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Create,
    Update,
    Delete,
}

impl Action {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

/// One change. `actor` is `None` for the server itself (`exchequer-server
/// invite`). `before`/`after` are the API representations of the entity,
/// never secrets.
pub struct Entry<'a> {
    pub actor: Option<TokenId>,
    pub action: Action,
    pub entity: &'a str,
    pub entity_id: Uuid,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
}

/// Records a change; returns the entry's ID.
pub async fn record(db: impl PgExecutor<'_>, e: Entry<'_>) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    sqlx::query!(
        "INSERT INTO audit_log (id, token_id, action, entity, entity_id, before, after)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        id,
        e.actor.map(|t| *t.as_uuid()),
        e.action.as_str(),
        e.entity,
        e.entity_id,
        e.before,
        e.after,
    )
    .execute(db)
    .await?;
    Ok(id)
}

/// A recorded change, with the name of the user whose token made it.
#[derive(Debug, Clone)]
pub struct Logged {
    /// IDs are UUIDv7: they sort in the order the changes were made.
    pub id: Uuid,
    pub at: OffsetDateTime,
    /// `create`, `update` or `delete`.
    pub action: String,
    pub entity_id: Uuid,
    /// `None` for the server itself.
    pub user_name: Option<String>,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
}

/// Every change to one entity, newest first.
pub async fn history(
    db: impl PgExecutor<'_>,
    entity: &str,
    entity_id: Uuid,
) -> Result<Vec<Logged>, sqlx::Error> {
    sqlx::query_as!(
        Logged,
        "SELECT a.id, a.at, a.action, a.entity_id, u.name AS \"user_name?\", a.before, a.after
         FROM audit_log a
         LEFT JOIN api_token t ON t.id = a.token_id
         LEFT JOIN app_user u ON u.id = t.user_id
         WHERE a.entity = $1 AND a.entity_id = $2
         ORDER BY a.id DESC",
        entity,
        entity_id,
    )
    .fetch_all(db)
    .await
}

/// The deletes of transactions that are still deleted (nothing was recorded
/// for them since, and none has their ID), newest first: at most `limit`,
/// those before the entry `before` if given.
pub async fn deleted_transactions(
    db: impl PgExecutor<'_>,
    before: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Logged>, sqlx::Error> {
    sqlx::query_as!(
        Logged,
        "SELECT a.id, a.at, a.action, a.entity_id, u.name AS \"user_name?\", a.before, a.after
         FROM audit_log a
         LEFT JOIN api_token t ON t.id = a.token_id
         LEFT JOIN app_user u ON u.id = t.user_id
         WHERE a.entity = 'transaction' AND a.action = 'delete'
           AND ($1::uuid IS NULL OR a.id < $1)
           AND NOT EXISTS (SELECT 1 FROM audit_log l
                           WHERE l.entity = a.entity AND l.entity_id = a.entity_id
                             AND l.id > a.id)
           AND NOT EXISTS (SELECT 1 FROM transaction x WHERE x.id = a.entity_id)
         ORDER BY a.id DESC
         LIMIT $2",
        before,
        limit,
    )
    .fetch_all(db)
    .await
}
