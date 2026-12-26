//! AI agents signing in through the browser (design §10): OAuth 2.1, as the
//! MCP specification asks for it. The agent sends the person to
//! `/oauth/authorize`; the web app shows who's asking and, approved, sends
//! them back with a code, which the agent changes at `/oauth/token` for an
//! access token (an hour) and a refresh token (used once, for the next pair).
//!
//! An agent's client ID is the address of its identity document, read when a
//! person signed in looks at the request, never before: nobody else can make
//! the server call out. Its tokens open what its
//! row in `api_token` says: `/mcp` alone, for now.

use std::sync::Arc;

use axum::extract::rejection::FormRejection;
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Extension, Form, Router};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use external_calls::identity::{Error as IdentityError, Identify, Identity};
use ledger::TokenId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use store::agents::{Code, SecretKind};
use store::tokens::{Access, Client};
use time::{Duration, OffsetDateTime};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use webauthn_rs::prelude::Url;

use crate::AppState;
use crate::auth::{self, Kind, Principal};
use crate::problem::{Json, Problem};
use crate::sessions::ClientOf;
use crate::tokens::{self, person_of};

/// How long an approval waits for its agent.
const CODE_LIFE: Duration = Duration::minutes(5);
const ACCESS_LIFE: Duration = Duration::hours(1);
/// How long an agent stays signed in without being used.
const IDLE_LIFE: Duration = Duration::days(90);
/// A refresh token used again within this is the same agent asking twice at
/// once; later, someone else has it.
const REUSE_GRACE: Duration = Duration::minutes(1);

/// Agents' sign-in, on when the server knows its own address.
#[derive(Clone)]
pub struct Agents {
    /// `EXCHEQUER_ORIGIN`, without a trailing slash.
    base: Arc<str>,
    identities: Arc<dyn Identify>,
}

impl Agents {
    #[must_use]
    pub fn new(origin: &str, identities: Arc<dyn Identify>) -> Self {
        Self {
            base: origin.trim_end_matches('/').into(),
            identities,
        }
    }

    /// The page of the web app at `path`.
    pub(crate) fn page(&self, path: &str) -> String {
        format!("{}/#{path}", self.base)
    }

    /// The MCP server's address, which tokens are for.
    fn resource(&self) -> String {
        format!("{}/mcp", self.base)
    }

    async fn identity(&self, client_id: &str) -> Result<Identity, IdentityError> {
        let (identities, url) = (self.identities.clone(), client_id.to_owned());
        tokio::task::spawn_blocking(move || identities.identity(&url))
            .await
            .unwrap_or_else(|e| Err(IdentityError::Transport(e.to_string())))
    }
}

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(check))
        .routes(routes!(approve))
}

/// OAuth's own endpoints, outside `/api/v1`. For a server under a path,
/// clients look for its metadata at the domain's root first, where the path
/// comes last, and then under the path, by `OpenID` Connect's name for it: so a
/// proxy need only pass the path on.
pub fn oauth() -> Router<AppState> {
    const RESOURCE: &str = "/.well-known/oauth-protected-resource";
    const SERVER: &str = "/.well-known/oauth-authorization-server";
    Router::new()
        .route(RESOURCE, get(resource_metadata))
        .route(&format!("{RESOURCE}/{{*path}}"), get(resource_metadata))
        .route(SERVER, get(server_metadata))
        .route(&format!("{SERVER}/{{*path}}"), get(server_metadata))
        .route("/.well-known/openid-configuration", get(openid_metadata))
        .route("/oauth/keys", get(keys))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
}

fn enabled(state: &AppState) -> Result<&Agents, Problem> {
    state
        .agents
        .as_ref()
        .ok_or_else(|| Problem::not_found().detail("the server has no EXCHEQUER_ORIGIN"))
}

// ------------------------------------------------------------ metadata ----

async fn resource_metadata(
    State(state): State<AppState>,
) -> Result<axum::Json<serde_json::Value>, Problem> {
    let agents = enabled(&state)?;
    Ok(axum::Json(serde_json::json!({
        "resource": agents.resource(),
        "resource_name": "Exchequer",
        "authorization_servers": [&*agents.base],
        "bearer_methods_supported": ["header"],
    })))
}

async fn server_metadata(
    State(state): State<AppState>,
) -> Result<axum::Json<serde_json::Value>, Problem> {
    Ok(axum::Json(describe(&enabled(&state)?.base)))
}

/// The same, with what `OpenID` Connect's format requires. It signs no ID
/// tokens, so it has no keys and no algorithms.
async fn openid_metadata(
    State(state): State<AppState>,
) -> Result<axum::Json<serde_json::Value>, Problem> {
    let base = &enabled(&state)?.base;
    let mut metadata = describe(base);
    metadata["jwks_uri"] = format!("{base}/oauth/keys").into();
    metadata["subject_types_supported"] = serde_json::json!(["public"]);
    metadata["id_token_signing_alg_values_supported"] = serde_json::json!([]);
    Ok(axum::Json(metadata))
}

async fn keys() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "keys": [] }))
}

fn describe(base: &str) -> serde_json::Value {
    serde_json::json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "revocation_endpoint": format!("{base}/oauth/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    })
}

/// The person's browser arrives here; the web app takes the request from
/// there, signing them in first if need be.
async fn authorize(
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Redirect, Problem> {
    let base = &enabled(&state)?.base;
    Ok(Redirect::to(&format!(
        "{base}/#/connect?{}",
        query.unwrap_or_default()
    )))
}

// ------------------------------------------------------------- approval ----

/// What an agent asks for: `/oauth/authorize`'s parameters.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentRequest {
    /// The address of the agent's identity document.
    client_id: String,
    redirect_uri: String,
    /// `code`.
    response_type: String,
    code_challenge: String,
    /// `S256`.
    code_challenge_method: String,
    /// Handed back to the agent as is.
    state: Option<String>,
    /// The MCP server's address.
    resource: Option<String>,
}

/// Who is asking, for the person to approve.
#[derive(Serialize, ToSchema)]
pub struct RequestingAgent {
    /// What it calls itself.
    name: String,
    /// The site that vouches for it.
    host: String,
    /// Where approving sends the browser.
    redirect_host: String,
    /// It runs on the approver's own computer: any program there could be
    /// the one asking.
    local: bool,
    /// How many days without use end its access.
    idle_days: i64,
    /// Where declining sends the browser.
    decline_url: String,
}

/// An agent approved: send the browser to `redirect_url`.
#[derive(Serialize, ToSchema)]
pub struct ApprovedAgent {
    redirect_url: String,
}

/// A request that holds up: from the client it says, going back to it.
struct Checked {
    name: String,
    host: String,
    redirect: Url,
    local: bool,
}

fn is_loopback(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    )
}

/// Whether the client registered this address. A program on the person's
/// computer listens on whatever port is free, so those are compared without
/// it (RFC 8252 §7.3).
fn registered(uri: &str, redirect: &Url, uris: &[String]) -> bool {
    uris.iter().any(|r| {
        r == uri
            || (redirect.scheme() == "http"
                && is_loopback(redirect)
                && Url::parse(r).is_ok_and(|r| {
                    (r.scheme(), r.host_str(), r.path(), r.query())
                        == (
                            redirect.scheme(),
                            redirect.host_str(),
                            redirect.path(),
                            redirect.query(),
                        )
                }))
    })
}

/// A client ID that can be an identity document's address: `https://`, with
/// a path, and written the one way.
fn client_url(id: &str) -> Option<Url> {
    let url = Url::parse(id).ok()?;
    (url.scheme() == "https"
        && url.as_str() == id
        && url.path() != "/"
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

/// The name a client gives itself, fit to show.
fn display_name(name: Option<&str>, host: &str) -> String {
    let name: String = name
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let name = name.trim();
    if name.is_empty() { host } else { name }.to_owned()
}

async fn checked(agents: &Agents, req: &AgentRequest) -> Result<Checked, Problem> {
    let invalid = |detail: &str| Problem::invalid(detail);
    if req.response_type != "code" {
        return Err(invalid("response_type must be code"));
    }
    if req.code_challenge_method != "S256" || req.code_challenge.len() != 43 {
        return Err(invalid("a code_challenge made with S256 is required"));
    }
    if let Some(r) = &req.resource
        && r.trim_end_matches('/') != agents.resource()
    {
        return Err(invalid("resource isn't this server's MCP address"));
    }
    let client = client_url(&req.client_id)
        .ok_or_else(|| invalid("client_id must be the https address of an identity document"))?;
    let redirect =
        Url::parse(&req.redirect_uri).map_err(|_| invalid("redirect_uri isn't an address"))?;
    let local = redirect.scheme() == "http" && is_loopback(&redirect);
    if (redirect.scheme() != "https" && !local) || redirect.fragment().is_some() {
        return Err(invalid(
            "redirect_uri must be https, or this computer's own address",
        ));
    }
    let identity = agents.identity(&req.client_id).await.map_err(|e| {
        tracing::warn!(error = %e, "agent's identity document");
        invalid("the agent's identity document can't be read")
    })?;
    if identity.client_id != req.client_id {
        return Err(invalid("the agent's identity document is another client's"));
    }
    if !registered(&req.redirect_uri, &redirect, &identity.redirect_uris) {
        return Err(invalid("the agent didn't register that redirect_uri"));
    }
    let host = client.host_str().unwrap_or_default().to_owned();
    Ok(Checked {
        name: display_name(identity.client_name.as_deref(), &host),
        host,
        redirect,
        local,
    })
}

/// The redirect back to the agent, with the outcome.
fn answer(agents: &Agents, redirect: &Url, outcome: (&str, &str), state: Option<&str>) -> String {
    let mut url = redirect.clone();
    let mut query = url.query_pairs_mut();
    query.append_pair(outcome.0, outcome.1);
    if let Some(s) = state {
        query.append_pair("state", s);
    }
    // Which server answered, so an agent using several can tell (RFC 9207).
    query.append_pair("iss", &agents.base);
    drop(query);
    url.into()
}

/// Look at an AI agent's request to sign in, before approving it. The server
/// reads the agent's identity document from the site that vouches for it.
#[utoipa::path(
    post,
    path = "/agents/check",
    tag = "agents",
    security(("bearer" = [])),
    request_body = AgentRequest,
    responses(
        (status = OK, body = RequestingAgent),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "Not a browser's token", body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "Agents can't sign in: no `EXCHEQUER_ORIGIN`", body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn check(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<AgentRequest>,
) -> Result<axum::Json<RequestingAgent>, Problem> {
    let agents = enabled(&state)?;
    person_of(&state.pool, principal).await?;
    let c = checked(agents, &req).await?;
    Ok(axum::Json(RequestingAgent {
        decline_url: answer(
            agents,
            &c.redirect,
            ("error", "access_denied"),
            req.state.as_deref(),
        ),
        name: c.name,
        host: c.host,
        redirect_host: c.redirect.host_str().unwrap_or_default().to_owned(),
        local: c.local,
        idle_days: IDLE_LIFE.whole_days(),
    }))
}

/// Approve an AI agent: it signs in as you, to `/mcp` alone.
#[utoipa::path(
    post,
    path = "/agents/approve",
    tag = "agents",
    security(("bearer" = [])),
    request_body = AgentRequest,
    responses(
        (status = OK, body = ApprovedAgent),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "Not a browser's token", body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "Agents can't sign in: no `EXCHEQUER_ORIGIN`", body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn approve(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<AgentRequest>,
) -> Result<axum::Json<ApprovedAgent>, Problem> {
    let agents = enabled(&state)?;
    let (user_id, passkey_id) = person_of(&state.pool, principal).await?;
    let c = checked(agents, &req).await?;
    let secret = auth::generate(Kind::AgentCode)?;
    let mut tx = state.pool.begin().await?;
    store::agents::prune(&mut tx).await?;
    store::agents::insert_code(
        &mut *tx,
        &Code {
            id: secret.id,
            secret_hash: secret.hash,
            client_id: req.client_id,
            name: c.name,
            redirect_uri: req.redirect_uri,
            challenge: req.code_challenge,
            user_id,
            passkey_id,
            expires_at: OffsetDateTime::now_utc() + CODE_LIFE,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(ApprovedAgent {
        redirect_url: answer(
            agents,
            &c.redirect,
            ("code", &secret.text),
            req.state.as_deref(),
        ),
    }))
}

// --------------------------------------------------------------- tokens ----

/// An error as OAuth words it (RFC 6749 §5.2).
struct Refused {
    error: &'static str,
    detail: &'static str,
}

const fn refused(error: &'static str, detail: &'static str) -> TokenError {
    TokenError::Refused(Refused { error, detail })
}

enum TokenError {
    Refused(Refused),
    Problem(Problem),
}

impl<E: Into<Problem>> From<E> for TokenError {
    fn from(e: E) -> Self {
        Self::Problem(e.into())
    }
}

impl IntoResponse for TokenError {
    fn into_response(self) -> Response {
        match self {
            Self::Refused(r) => (
                StatusCode::BAD_REQUEST,
                [(header::CACHE_CONTROL, "no-store")],
                axum::Json(serde_json::json!({
                    "error": r.error,
                    "error_description": r.detail,
                })),
            )
                .into_response(),
            Self::Problem(p) => p.into_response(),
        }
    }
}

#[derive(Deserialize)]
struct TokenRequest {
    grant_type: String,
    client_id: Option<String>,
    resource: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
}

#[derive(Serialize)]
struct TokenPair {
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
    refresh_token: String,
}

async fn token(
    State(state): State<AppState>,
    ClientOf(client): ClientOf,
    form: Result<Form<TokenRequest>, FormRejection>,
) -> Result<Response, TokenError> {
    let agents = enabled(&state)?;
    let Ok(Form(req)) = form else {
        return Err(refused("invalid_request", "not a token request"));
    };
    if req
        .resource
        .as_ref()
        .is_some_and(|r| r.trim_end_matches('/') != agents.resource())
    {
        return Err(refused("invalid_target", "not this server's MCP address"));
    }
    let pair = match req.grant_type.as_str() {
        "authorization_code" => collect(&state, &client, &req).await?,
        "refresh_token" => refresh(&state, &req).await?,
        _ => return Err(refused("unsupported_grant_type", "unknown grant_type")),
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], axum::Json(pair)).into_response())
}

/// PKCE: whether the verifier is the one the challenge was made from.
fn verifies(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge
}

/// An approved agent collects its first tokens. A code is used up by the
/// first try, right or wrong.
async fn collect(
    state: &AppState,
    client: &Client,
    req: &TokenRequest,
) -> Result<TokenPair, TokenError> {
    const GONE: TokenError = refused("invalid_grant", "the code is wrong, used or expired");
    let presented = req.code.as_deref().unwrap_or_default();
    let id = auth::id_of(Kind::AgentCode, presented).ok_or(GONE)?;
    let code = store::agents::take_code(&state.pool, id)
        .await?
        .ok_or(GONE)?;
    if !auth::check(Kind::AgentCode, presented, |_| Some(code.secret_hash))
        || req.client_id.as_ref() != Some(&code.client_id)
        || req.redirect_uri.as_ref() != Some(&code.redirect_uri)
        || !verifies(
            req.code_verifier.as_deref().unwrap_or_default(),
            &code.challenge,
        )
    {
        return Err(GONE);
    }
    let mut tx = state.pool.begin().await?;
    // The approver may have been removed since.
    store::users::find(&mut *tx, code.user_id)
        .await?
        .filter(|u| u.removed_at.is_none())
        .ok_or(GONE)?;
    let (row, _) = tokens::issue(
        &mut tx,
        None,
        store::tokens::NewToken::Agent(code.passkey_id),
        code.user_id,
        OffsetDateTime::now_utc() + IDLE_LIFE,
        client,
    )
    .await?;
    store::agents::insert(&mut *tx, row.id, &code.client_id, &code.name).await?;
    let pair = new_pair(&mut tx, row.id).await?;
    tx.commit().await?;
    Ok(pair)
}

async fn refresh(state: &AppState, req: &TokenRequest) -> Result<TokenPair, TokenError> {
    const GONE: TokenError = refused("invalid_grant", "the refresh token is wrong or expired");
    let presented = req.refresh_token.as_deref().unwrap_or_default();
    let id = auth::id_of(Kind::AgentRefresh, presented).ok_or(GONE)?;
    let mut tx = state.pool.begin().await?;
    store::agents::lock_secret(&mut *tx, id).await?;
    let secret = store::agents::secret(&mut *tx, id, SecretKind::Refresh)
        .await?
        .ok_or(GONE)?;
    let hash = secret.secret_hash.clone();
    if !auth::check(Kind::AgentRefresh, presented, |_| Some(hash))
        || req.client_id.as_ref() != Some(&secret.client_id)
    {
        return Err(GONE);
    }
    let now = OffsetDateTime::now_utc();
    if !store::tokens::find(&mut *tx, secret.token_id)
        .await?
        .is_some_and(|t| t.active(now))
    {
        return Err(GONE);
    }
    if secret.used_at.is_some_and(|t| now - t > REUSE_GRACE) {
        tracing::warn!("an agent's refresh token was used twice: signing the agent out");
        tokens::revoke(&mut tx, Some(secret.token_id), secret.token_id).await?;
        tx.commit().await?;
        return Err(GONE);
    }
    store::agents::use_secret(&mut *tx, id).await?;
    store::agents::extend(&mut *tx, secret.token_id, now + IDLE_LIFE).await?;
    store::agents::prune(&mut tx).await?;
    let pair = new_pair(&mut tx, secret.token_id).await?;
    tx.commit().await?;
    Ok(pair)
}

async fn new_pair(tx: &mut sqlx::PgConnection, token: TokenId) -> Result<TokenPair, Problem> {
    let now = OffsetDateTime::now_utc();
    let access = auth::generate(Kind::AgentAccess)?;
    let refresh = auth::generate(Kind::AgentRefresh)?;
    for (secret, kind, life) in [
        (&access, SecretKind::Access, ACCESS_LIFE),
        (&refresh, SecretKind::Refresh, IDLE_LIFE),
    ] {
        store::agents::insert_secret(&mut *tx, secret.id, token, kind, &secret.hash, now + life)
            .await?;
    }
    Ok(TokenPair {
        access_token: access.text,
        token_type: "Bearer",
        expires_in: ACCESS_LIFE.whole_seconds(),
        refresh_token: refresh.text,
    })
}

#[derive(Deserialize)]
struct RevokeRequest {
    token: String,
}

/// The agent signs itself out, with either of its tokens (RFC 7009). A token
/// that's gone already is no error.
async fn revoke(
    State(state): State<AppState>,
    form: Result<Form<RevokeRequest>, FormRejection>,
) -> Result<StatusCode, TokenError> {
    enabled(&state)?;
    let Ok(Form(req)) = form else {
        return Err(refused("invalid_request", "token is required"));
    };
    for (kind, stored) in [
        (Kind::AgentAccess, SecretKind::Access),
        (Kind::AgentRefresh, SecretKind::Refresh),
    ] {
        if let Some(token) = holder(&state, &req.token, kind, stored).await? {
            let mut tx = state.pool.begin().await?;
            tokens::revoke(&mut tx, Some(token), token).await?;
            tx.commit().await?;
        }
    }
    Ok(StatusCode::OK)
}

/// The agent holding this secret, if it's right.
pub(crate) async fn holder(
    state: &AppState,
    presented: &str,
    kind: Kind,
    stored: SecretKind,
) -> Result<Option<TokenId>, sqlx::Error> {
    let Some(id) = auth::id_of(kind, presented) else {
        return Ok(None);
    };
    Ok(store::agents::secret(&state.pool, id, stored)
        .await?
        .filter(|s| auth::check(kind, presented, |_| Some(s.secret_hash.clone())))
        .map(|s| s.token_id))
}

/// Middleware for `/mcp`. Without a token that opens it, the answer says where
/// to get one.
pub async fn require(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, Problem> {
    let agents = enabled(&state)?;
    let principal =
        auth::authenticate(&state, req.headers(), auth::peer(&req), Access::Mcp).await?;
    let Some(principal) = principal else {
        let mut res = Problem::unauthorized().into_response();
        let challenge = format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
            agents.base
        );
        res.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_str(&challenge).map_err(|_| Problem::internal())?,
        );
        return Ok(res);
    };
    req.extensions_mut().insert(principal);
    Ok(next.run(req).await)
}

#[cfg(test)]
mod tests;
