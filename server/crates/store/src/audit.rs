//! The append-only audit log: who changed what (design §3.1).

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

pub async fn record(db: impl PgExecutor<'_>, e: Entry<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO audit_log (id, token_id, action, entity, entity_id, before, after)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        Uuid::now_v7(),
        e.actor.map(|t| *t.as_uuid()),
        e.action.as_str(),
        e.entity,
        e.entity_id,
        e.before,
        e.after,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Who a token acts as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub token_id: Uuid,
    /// The user it belongs to.
    pub user_name: Option<String>,
    /// What acts for them, by the name it goes by: an AI agent's own, or a
    /// script's token's. `None` for the user in person.
    pub via: Option<String>,
}

/// Who these tokens act as, revoked ones included.
pub async fn actors(db: impl PgExecutor<'_>, tokens: &[Uuid]) -> Result<Vec<Actor>, sqlx::Error> {
    sqlx::query_as!(
        Actor,
        r#"SELECT t.id AS "token_id!", u.name AS "user_name?",
                  CASE t.kind WHEN 'agent' THEN g.name
                              WHEN 'script' THEN t.name
                              WHEN 'cli' THEN 'exchequer-cli' END AS via
           FROM api_token t
           LEFT JOIN app_user u ON u.id = t.user_id
           LEFT JOIN agent g ON g.token_id = t.id
           WHERE t.id = ANY($1)"#,
        tokens,
    )
    .fetch_all(db)
    .await
}

/// Entities whose entries aren't changes to back up: a sign-in writes them.
/// Any other's are, so every change to what a backup is for needs an entry
/// (the API's tests check each request).
pub const SIGN_INS: [&str; 2] = ["token", "invite"];

/// When the first change worth a backup after `since` was made (the first
/// ever, without one); `None` if there's none.
pub async fn first_change(
    db: impl PgExecutor<'_>,
    since: Option<OffsetDateTime>,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT min(at) FROM audit_log
         WHERE ($1::timestamptz IS NULL OR at > $1) AND entity <> ALL($2::text[])",
        since,
        &SIGN_INS as &[&str],
    )
    .fetch_one(db)
    .await
}
