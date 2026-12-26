//! AI agents signed in through the browser (design §10): the codes they
//! collect once approved, and their access and refresh tokens. Only SHA-256
//! hashes of secrets are stored.

use ledger::{PasskeyId, TokenId, UserId};
use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

/// An approval waiting for its agent.
#[derive(Debug, Clone)]
pub struct Code {
    pub id: Uuid,
    pub secret_hash: String,
    pub client_id: String,
    pub name: String,
    pub redirect_uri: String,
    /// PKCE's S256 code challenge.
    pub challenge: String,
    pub user_id: UserId,
    /// The passkey the approver signed in with.
    pub passkey_id: Option<PasskeyId>,
    pub expires_at: OffsetDateTime,
}

pub async fn insert_code(db: impl PgExecutor<'_>, c: &Code) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO agent_code (id, secret_hash, client_id, name, redirect_uri, challenge,
                                 user_id, passkey_id, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        c.id,
        c.secret_hash,
        c.client_id,
        c.name,
        c.redirect_uri,
        c.challenge,
        c.user_id.as_uuid(),
        c.passkey_id.map(|p| *p.as_uuid()),
        c.expires_at,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Takes the code out, so it's used once; `None` if there's none or it
/// expired.
pub async fn take_code(db: impl PgExecutor<'_>, id: Uuid) -> Result<Option<Code>, sqlx::Error> {
    sqlx::query!(
        "DELETE FROM agent_code WHERE id = $1 AND expires_at > now()
         RETURNING id, secret_hash, client_id, name, redirect_uri, challenge, user_id,
                   passkey_id, expires_at",
        id,
    )
    .fetch_optional(db)
    .await
    .map(|r| {
        r.map(|r| Code {
            id: r.id,
            secret_hash: r.secret_hash,
            client_id: r.client_id,
            name: r.name,
            redirect_uri: r.redirect_uri,
            challenge: r.challenge,
            user_id: UserId::from_uuid(r.user_id),
            passkey_id: r.passkey_id.map(PasskeyId::from_uuid),
            expires_at: r.expires_at,
        })
    })
}

/// Forgets every code: what was approved and not collected no longer counts.
pub async fn forget_codes(db: impl PgExecutor<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM agent_code").execute(db).await?;
    Ok(())
}

/// Forgets the codes and tokens that have expired.
pub async fn prune(db: &mut sqlx::PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM agent_code WHERE expires_at <= now()")
        .execute(&mut *db)
        .await?;
    sqlx::query!("DELETE FROM agent_secret WHERE expires_at <= now()")
        .execute(&mut *db)
        .await?;
    Ok(())
}

/// Names the agent a token (of kind `agent`) is for.
pub async fn insert(
    db: impl PgExecutor<'_>,
    token: TokenId,
    client_id: &str,
    name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO agent (token_id, client_id, name) VALUES ($1, $2, $3)",
        token.as_uuid(),
        client_id,
        name,
    )
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Access,
    Refresh,
}

impl SecretKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Refresh => "refresh",
        }
    }
}

pub async fn insert_secret(
    db: impl PgExecutor<'_>,
    id: Uuid,
    token: TokenId,
    kind: SecretKind,
    secret_hash: &str,
    expires_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO agent_secret (id, token_id, kind, secret_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
        id,
        token.as_uuid(),
        kind.as_str(),
        secret_hash,
        expires_at,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// An access or refresh token that hasn't expired.
#[derive(Debug, Clone)]
pub struct Secret {
    pub token_id: TokenId,
    pub secret_hash: String,
    pub client_id: String,
    /// When a refresh token was first used.
    pub used_at: Option<OffsetDateTime>,
}

/// Holds the secret until the transaction ends, before reading it: a refresh
/// token's use is decided once.
pub async fn lock_secret(db: impl PgExecutor<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!("SELECT id FROM agent_secret WHERE id = $1 FOR UPDATE", id)
        .fetch_optional(db)
        .await?;
    Ok(())
}

pub async fn secret(
    db: impl PgExecutor<'_>,
    id: Uuid,
    kind: SecretKind,
) -> Result<Option<Secret>, sqlx::Error> {
    sqlx::query!(
        "SELECT s.token_id, s.secret_hash, a.client_id, s.used_at
         FROM agent_secret s JOIN agent a ON a.token_id = s.token_id
         WHERE s.id = $1 AND s.kind = $2 AND s.expires_at > now()",
        id,
        kind.as_str(),
    )
    .fetch_optional(db)
    .await
    .map(|r| {
        r.map(|r| Secret {
            token_id: TokenId::from_uuid(r.token_id),
            secret_hash: r.secret_hash,
            client_id: r.client_id,
            used_at: r.used_at,
        })
    })
}

/// Notes a refresh token's first use.
pub async fn use_secret(db: impl PgExecutor<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE agent_secret SET used_at = coalesce(used_at, now()) WHERE id = $1",
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// An agent in use lasts longer.
pub async fn extend(
    db: impl PgExecutor<'_>,
    token: TokenId,
    expires_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE api_token SET expires_at = $2 WHERE id = $1 AND kind = 'agent'",
        token.as_uuid(),
        expires_at,
    )
    .execute(db)
    .await?;
    Ok(())
}
