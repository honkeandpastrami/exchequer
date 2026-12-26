//! Bearer-token authentication (design §10).
//!
//! A token looks like `exq_<id>_<secret>`: 32 hex digits of token ID, then 64
//! hex digits (256 bits) of random secret. The server stores only the SHA-256
//! of the secret, finds the token by its ID, and compares hashes in constant
//! time. Invites (`exi_`) and the CLI's device codes (`exd_`) are made and
//! checked the same way, and so are an AI agent's: the code it collects once
//! approved (`exc_`), and its access (`exa_`) and refresh (`exr_`) tokens.
//!
//! SHA-256 rather than a password hash (argon2, bcrypt) on purpose: those are
//! deliberately slow to protect *guessable* passwords. A 256-bit random secret
//! can't be guessed, so a fast hash is just as safe, and costs microseconds
//! per request instead of milliseconds.
//!
//! Everything under `/auth` is how a token is obtained, so it needs none.
//! Every token comes from a signed-in user; the first user signs in with an
//! invite made on the server (`exchequer-server invite`).

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::Response;
use ledger::TokenId;
use sha2::{Digest, Sha256};
use store::agents::SecretKind;
use store::tokens::{Access, TokenRow};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::AppState;
use crate::problem::Problem;

/// Who is making the request: their token, and the session using it.
/// Available to handlers as an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Principal {
    pub token: TokenId,
    pub session: Uuid,
}

impl Principal {
    /// The token recorded in the audit log.
    #[must_use]
    pub const fn actor(self) -> Option<TokenId> {
        Some(self.token)
    }
}

/// What a secret is for: its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Token,
    Invite,
    Device,
    AgentCode,
    AgentAccess,
    AgentRefresh,
}

impl Kind {
    const fn prefix(self) -> &'static str {
        match self {
            Self::Token => "exq_",
            Self::Invite => "exi_",
            Self::Device => "exd_",
            Self::AgentCode => "exc_",
            Self::AgentAccess => "exa_",
            Self::AgentRefresh => "exr_",
        }
    }
}

/// A freshly generated secret. `text` is shown exactly once; the database
/// keeps `hash`.
pub struct NewSecret {
    pub id: Uuid,
    pub text: String,
    pub hash: String,
}

/// Generates a secret of this kind under a fresh ID.
pub fn generate(kind: Kind) -> Result<NewSecret, Problem> {
    let id = Uuid::now_v7();
    let secret = hex(&random::<32>()?);
    Ok(NewSecret {
        id,
        hash: hash(&secret),
        text: format!("{}{}_{secret}", kind.prefix(), id.simple()),
    })
}

/// `N` random bytes from the operating system.
pub(crate) fn random<const N: usize>() -> Result<[u8; N], Problem> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| Problem::internal())?;
    Ok(bytes)
}

/// Hex SHA-256 of a secret: what the database stores.
fn hash(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// The ID in a secret of this kind, if it's well formed and its hash is
/// `stored`, compared in constant time.
pub fn check(kind: Kind, presented: &str, stored: impl FnOnce(Uuid) -> Option<String>) -> bool {
    let Some((id, secret)) = parse(kind, presented) else {
        return false;
    };
    stored(id).is_some_and(|h| bool::from(hash(secret).as_bytes().ct_eq(h.as_bytes())))
}

/// The ID in a well-formed secret of this kind.
pub fn id_of(kind: Kind, presented: &str) -> Option<Uuid> {
    parse(kind, presented).map(|(id, _)| id)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Splits `<prefix><id>_<secret>`; `None` if malformed.
fn parse(kind: Kind, presented: &str) -> Option<(Uuid, &str)> {
    let (id, secret) = presented.strip_prefix(kind.prefix())?.split_once('_')?;
    let valid_secret = secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit());
    (id.len() == 32 && valid_secret)
        .then(|| Uuid::try_parse(id).ok().map(|u| (u, secret)))
        .flatten()
}

/// The request's bearer token.
pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// The address the request came from.
pub(crate) fn peer(req: &Request) -> Option<SocketAddr> {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0)
}

/// Who is asking to use `door`, for the API and `/mcp` alike: the holder of a
/// working token that opens it. `None` for anyone else.
pub(crate) async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    door: Access,
) -> Result<Option<Principal>, Problem> {
    let Some(token) = presented_token(state, headers).await? else {
        return Ok(None);
    };
    if !token.active(OffsetDateTime::now_utc()) || !token.access.contains(&door) {
        return Ok(None);
    }
    store::tokens::used(&state.pool, token.id).await?;
    let client = crate::sessions::client(headers, peer);
    let session = store::tokens::session_used(&state.pool, token.id, token.kind, &client).await?;
    Ok(Some(Principal {
        token: token.id,
        session,
    }))
}

/// The token a request's bearer secret belongs to: the token's own, or an
/// access token of an agent's.
async fn presented_token(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<TokenRow>, Problem> {
    let Some(presented) = bearer(headers) else {
        return Ok(None);
    };
    if let Some(id) = id_of(Kind::Token, presented) {
        let row = store::tokens::find(&state.pool, TokenId::from_uuid(id)).await?;
        return Ok(row.filter(|t| check(Kind::Token, presented, |_| Some(t.secret_hash.clone()))));
    }
    match crate::agents::holder(state, presented, Kind::AgentAccess, SecretKind::Access).await? {
        Some(id) => Ok(store::tokens::find(&state.pool, id).await?),
        None => Ok(None),
    }
}

/// Middleware for every `/api/v1` route.
pub async fn require(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, Problem> {
    // Inside the nested router the path is relative to `/api/v1`.
    let path = req.uri().path();
    if path == "/auth" || path.starts_with("/auth/") {
        return Ok(next.run(req).await);
    }
    let principal = authenticate(&state, req.headers(), peer(&req), Access::Api)
        .await?
        .ok_or_else(Problem::unauthorized)?;
    req.extensions_mut().insert(principal);
    Ok(next.run(req).await)
}

#[cfg(test)]
mod tests;
