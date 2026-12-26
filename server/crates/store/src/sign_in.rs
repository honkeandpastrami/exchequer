//! Sign-ins in progress (design §10): passkey ceremonies, short-lived and
//! used once.

use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Register,
    SignIn,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::SignIn => "sign_in",
        }
    }
}

/// Forgets every ceremony that has expired.
pub async fn prune(db: &mut sqlx::PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM auth_ceremony WHERE expires_at <= now()")
        .execute(&mut *db)
        .await?;
    Ok(())
}

pub async fn start(
    db: impl PgExecutor<'_>,
    id: Uuid,
    kind: Kind,
    invite: Option<Uuid>,
    state: &serde_json::Value,
    expires_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO auth_ceremony (id, kind, invite_id, state, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
        id,
        kind.as_str(),
        invite,
        state,
        expires_at,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Takes the ceremony out, so it can't be finished twice: its invite and
/// state, or `None` if there's no such ceremony of this kind or it expired.
pub async fn take(
    db: impl PgExecutor<'_>,
    id: Uuid,
    kind: Kind,
) -> Result<Option<(Option<Uuid>, serde_json::Value)>, sqlx::Error> {
    sqlx::query!(
        "DELETE FROM auth_ceremony WHERE id = $1 AND kind = $2 AND expires_at > now()
         RETURNING invite_id, state",
        id,
        kind.as_str(),
    )
    .fetch_optional(db)
    .await
    .map(|r| r.map(|r| (r.invite_id, r.state)))
}
