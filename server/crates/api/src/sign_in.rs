//! `/api/v1/auth`: getting a token without one. Registering a
//! passkey from an invite, and signing in with one.
//!
//! Each passkey ceremony is two calls: the first returns the options for the
//! browser's `navigator.credentials` and keeps the challenge in the database
//! for five minutes; the second, given the browser's answer, takes it out
//! (so it's used once), checks the answer and starts a session.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use store::audit::{self, Action};
use store::sign_in::Kind;
use time::{Duration, OffsetDateTime};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey as Credential, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Webauthn, WebauthnBuilder,
};

use crate::AppState;
use crate::auth;
use crate::backups;
use crate::problem::{Json, Path, Problem, is_unique_violation};
use crate::sessions::ClientOf;
use crate::tokens;
use crate::users::{User, valid_name};

/// How long a ceremony's challenge lasts.
const CEREMONY_LIFE: Duration = Duration::minutes(5);
/// How long a browser stays signed in.
const SESSION_LIFE: Duration = Duration::days(30);
/// The relying party for `origin` (`https://host[:port]`, any path ignored):
/// passkeys are bound to its host.
pub fn passkeys(origin: &str) -> Result<Arc<Webauthn>, String> {
    let url = Url::parse(origin).map_err(|e| format!("{origin:?}: {e}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| format!("{origin:?} has no host"))?
        .to_owned();
    // Browsers offer passkeys only to secure origins: HTTPS, or this machine.
    if url.scheme() != "https" && !(url.scheme() == "http" && host == "localhost") {
        return Err(format!("{origin:?} must be https:// (or http://localhost)"));
    }
    let origin = Url::parse(&url.origin().ascii_serialization()).map_err(|e| e.to_string())?;
    WebauthnBuilder::new(&host, &origin)
        .and_then(|b| b.rp_name("Exchequer").build())
        .map(Arc::new)
        .map_err(|e| format!("{origin}: {e}"))
}

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(info))
        .routes(routes!(start_register))
        .routes(routes!(finish_register))
        .routes(routes!(start_sign_in))
        .routes(routes!(finish_sign_in))
        .routes(routes!(open_backup))
}

/// What this server offers.
#[derive(Serialize, ToSchema)]
pub struct AuthInfo {
    /// Whether passkey sign-in is on (`EXCHEQUER_ORIGIN` is set).
    passkeys: bool,
}

/// A ceremony started: hand `options` to the browser.
#[derive(Serialize, ToSchema)]
pub struct Ceremony {
    id: Uuid,
    /// Whose passkey a registration makes; none when signing in.
    user: Option<String>,
    /// For `navigator.credentials.create` or `.get`, binary fields as
    /// base64url: `{ "publicKey": … }`.
    options: serde_json::Value,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartRegistration {
    /// The invite's code.
    invite: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FinishRegistration {
    /// The browser's `PublicKeyCredential`, as JSON (binary fields base64url).
    credential: serde_json::Value,
    /// What to call the passkey, e.g. `iPhone`.
    name: Option<String>,
    /// The secret the passkey gives this app (WebAuthn's PRF extension), as
    /// base64url: what only it can open, such as backups in the cloud, is
    /// encrypted to the key it makes. The secret isn't kept.
    backup_secret: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FinishSignIn {
    /// The browser's `PublicKeyCredential`, as JSON (binary fields base64url).
    credential: serde_json::Value,
    /// The secret the passkey gives this app (WebAuthn's PRF extension), as
    /// base64url: what only it can open, such as backups in the cloud, is
    /// encrypted to the key it makes. The secret isn't kept.
    backup_secret: Option<String>,
}

/// A browser signed in: send `token` as the bearer token until it expires.
#[derive(Serialize, ToSchema)]
pub struct SignedIn {
    /// Shown only in this response.
    token: String,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
    user: User,
}

fn webauthn(state: &AppState) -> Result<&Webauthn, Problem> {
    state.passkeys.as_deref().ok_or_else(|| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "passkeys-off",
            "Passkey sign-in is off",
        )
        .detail("the server has no EXCHEQUER_ORIGIN; sign in with a token")
    })
}

fn rejected() -> Problem {
    Problem::unauthorized().detail("that passkey wasn't accepted; start again")
}

fn to_json(v: &impl Serialize) -> Result<serde_json::Value, Problem> {
    serde_json::to_value(v).map_err(|_| Problem::internal())
}

/// Signs the browser in as the user, with the passkey: a token that
/// expires, and its session.
async fn session(
    tx: &mut sqlx::PgConnection,
    user: store::users::UserRow,
    passkey: ledger::PasskeyId,
    client: &store::tokens::Client,
) -> Result<SignedIn, Problem> {
    let expires_at = OffsetDateTime::now_utc() + SESSION_LIFE;
    let (_, token) = tokens::issue(
        tx,
        None,
        store::tokens::NewToken::Browser(Some(passkey)),
        user.id,
        expires_at,
        client,
    )
    .await?;
    let passkeys = store::users::passkeys(&mut *tx).await?;
    Ok(SignedIn {
        token,
        expires_at,
        user: User::new(user, &passkeys),
    })
}

/// What this server offers for signing in.
#[utoipa::path(
    get,
    path = "/auth",
    tag = "auth",
    responses((status = OK, body = AuthInfo)),
)]
async fn info(State(state): State<AppState>) -> axum::Json<AuthInfo> {
    axum::Json(AuthInfo {
        passkeys: state.passkeys.is_some(),
    })
}

/// Start registering a passkey with an invite.
#[utoipa::path(
    post,
    path = "/auth/register",
    tag = "auth",
    request_body = StartRegistration,
    responses(
        (status = OK, body = Ceremony),
        (status = NOT_FOUND, description = "No such invite, or it was used or expired", body = Problem, content_type = "application/problem+json"),
        (status = SERVICE_UNAVAILABLE, description = "Passkey sign-in is off", body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn start_register(
    State(state): State<AppState>,
    Json(req): Json<StartRegistration>,
) -> Result<axum::Json<Ceremony>, Problem> {
    let webauthn = webauthn(&state)?;
    let gone = || Problem::not_found().detail("this invite was used, expired or doesn't exist");
    let mut tx = state.pool.begin().await?;
    store::sign_in::prune(&mut tx).await?;
    let id = auth::id_of(auth::Kind::Invite, &req.invite).ok_or_else(gone)?;
    let invite = store::users::open_invite(&mut *tx, id)
        .await?
        .ok_or_else(gone)?;
    if !auth::check(auth::Kind::Invite, &req.invite, |_| {
        Some(invite.secret_hash.clone())
    }) {
        return Err(gone());
    }
    let user = store::users::find(&mut *tx, invite.user_id)
        .await?
        .ok_or_else(gone)?;
    let existing = store::users::credential_ids(&mut *tx, user.id).await?;
    let (options, registration) = webauthn
        .start_passkey_registration(*user.id.as_uuid(), &user.name, &user.name, Some(existing))
        .map_err(|_| Problem::internal())?;
    // A discoverable credential, so signing in needs no user name. Platform
    // passkeys are discoverable anyway; this asks security keys for it too.
    let mut options = to_json(&options)?;
    let selection = &mut options["publicKey"]["authenticatorSelection"];
    selection["residentKey"] = "required".into();
    selection["requireResidentKey"] = true.into();
    let ceremony = Uuid::now_v7();
    let expires_at = OffsetDateTime::now_utc() + CEREMONY_LIFE;
    store::sign_in::start(
        &mut *tx,
        ceremony,
        Kind::Register,
        Some(invite.id),
        &to_json(&registration)?,
        expires_at,
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(Ceremony {
        id: ceremony,
        user: Some(user.name),
        options,
    }))
}

/// Finish registering: the passkey is kept, the invite used up, and the
/// browser signed in as its user.
#[utoipa::path(
    post,
    path = "/auth/register/{id}",
    tag = "auth",
    params(("id" = Uuid, Path, description = "Ceremony ID")),
    request_body = FinishRegistration,
    responses(
        (status = OK, body = SignedIn),
        (status = UNAUTHORIZED, description = "The passkey wasn't accepted, or the ceremony expired", body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "That passkey is registered already", body = Problem, content_type = "application/problem+json"),
        (status = SERVICE_UNAVAILABLE, description = "Passkey sign-in is off", body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn finish_register(
    State(state): State<AppState>,
    ClientOf(client): ClientOf,
    Path(id): Path<Uuid>,
    Json(req): Json<FinishRegistration>,
) -> Result<axum::Json<SignedIn>, Problem> {
    let webauthn = webauthn(&state)?;
    let mut tx = state.pool.begin().await?;
    let (Some(invite), registration) = store::sign_in::take(&mut *tx, id, Kind::Register)
        .await?
        .ok_or_else(rejected)?
    else {
        return Err(Problem::internal());
    };
    // Taken out: whatever happens next, this ceremony is over.
    tx.commit().await?;

    let registration: PasskeyRegistration =
        serde_json::from_value(registration).map_err(|_| Problem::internal())?;
    let response: RegisterPublicKeyCredential =
        serde_json::from_value(req.credential).map_err(|_| rejected())?;
    let credential = webauthn
        .finish_passkey_registration(&response, &registration)
        .map_err(|_| rejected())?;

    let mut tx = state.pool.begin().await?;
    let open = store::users::open_invite(&mut *tx, invite)
        .await?
        .ok_or_else(rejected)?;
    if !store::users::use_invite(&mut *tx, invite).await? {
        return Err(rejected());
    }
    let user = store::users::find(&mut *tx, open.user_id)
        .await?
        .ok_or_else(rejected)?;
    let name = match req.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => valid_name(n)?.to_owned(),
        _ => format!("Passkey of {}", OffsetDateTime::now_utc().date()),
    };
    let passkey = store::users::insert_passkey(
        &mut *tx,
        ledger::PasskeyId::new(),
        user.id,
        credential.cred_id().as_ref(),
        &name,
        &to_json(&credential)?,
    )
    .await
    .map_err(|e| {
        if is_unique_violation(&e) {
            Problem::conflict("that passkey is registered already")
        } else {
            e.into()
        }
    })?;
    let key = backups::Key::of(req.backup_secret.as_deref())?;
    let new_key = key.save(&mut tx, user.id, credential.cred_id()).await?;
    let session = session(&mut tx, user, passkey.id, &client).await?;
    let token = auth::id_of(auth::Kind::Token, &session.token).map(ledger::TokenId::from_uuid);
    audit::record(
        &mut *tx,
        audit::Entry {
            actor: token,
            action: Action::Create,
            entity: "passkey",
            entity_id: *passkey.id.as_uuid(),
            before: None,
            after: Some(serde_json::json!({
                "user_id": passkey.user_id.as_uuid(),
                "name": passkey.name,
            })),
        },
    )
    .await?;
    tx.commit().await?;
    if new_key {
        state.backups.copy();
    }
    Ok(axum::Json(session))
}

/// Start signing in: the browser offers the passkeys it holds for this
/// server.
#[utoipa::path(
    post,
    path = "/auth/sign-in",
    tag = "auth",
    responses(
        (status = OK, body = Ceremony),
        (status = SERVICE_UNAVAILABLE, description = "Passkey sign-in is off", body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn start_sign_in(State(state): State<AppState>) -> Result<axum::Json<Ceremony>, Problem> {
    let webauthn = webauthn(&state)?;
    let (mut options, authentication) = webauthn
        .start_discoverable_authentication()
        .map_err(|_| Problem::internal())?;
    // Started by a button, so the browser's usual dialog, not autofill.
    options.mediation = None;
    let mut tx = state.pool.begin().await?;
    store::sign_in::prune(&mut tx).await?;
    let id = Uuid::now_v7();
    store::sign_in::start(
        &mut *tx,
        id,
        Kind::SignIn,
        None,
        &to_json(&authentication)?,
        OffsetDateTime::now_utc() + CEREMONY_LIFE,
    )
    .await?;
    tx.commit().await?;
    Ok(axum::Json(Ceremony {
        id,
        user: None,
        options: to_json(&options)?,
    }))
}

/// Finish signing in with the browser's answer.
#[utoipa::path(
    post,
    path = "/auth/sign-in/{id}",
    tag = "auth",
    params(("id" = Uuid, Path, description = "Ceremony ID")),
    request_body = FinishSignIn,
    responses(
        (status = OK, body = SignedIn),
        (status = UNAUTHORIZED, description = "The passkey wasn't accepted, or the ceremony expired", body = Problem, content_type = "application/problem+json"),
        (status = SERVICE_UNAVAILABLE, description = "Passkey sign-in is off", body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn finish_sign_in(
    State(state): State<AppState>,
    ClientOf(client): ClientOf,
    Path(id): Path<Uuid>,
    Json(req): Json<FinishSignIn>,
) -> Result<axum::Json<SignedIn>, Problem> {
    let webauthn = webauthn(&state)?;
    let mut tx = state.pool.begin().await?;
    let (_, authentication) = store::sign_in::take(&mut *tx, id, Kind::SignIn)
        .await?
        .ok_or_else(rejected)?;
    tx.commit().await?;

    let authentication: DiscoverableAuthentication =
        serde_json::from_value(authentication).map_err(|_| Problem::internal())?;
    let response: PublicKeyCredential =
        serde_json::from_value(req.credential).map_err(|_| rejected())?;
    let (user_id, credential_id) = webauthn
        .identify_discoverable_authentication(&response)
        .map_err(|_| rejected())?;

    let mut tx = state.pool.begin().await?;
    let row = store::users::passkey_by_credential(&mut *tx, credential_id)
        .await?
        .filter(|p| *p.user_id.as_uuid() == user_id)
        .ok_or_else(rejected)?;
    let mut credential: Credential =
        serde_json::from_value(row.credential).map_err(|_| Problem::internal())?;
    let result = webauthn
        .finish_discoverable_authentication_v2(&response, authentication, &credential)
        .map_err(|_| rejected())?;
    credential.update_credential(&result);
    store::users::passkey_used(&mut *tx, row.id, &to_json(&credential)?).await?;
    let user = store::users::find(&mut *tx, row.user_id)
        .await?
        .filter(|u| u.removed_at.is_none())
        .ok_or_else(rejected)?;
    let key = backups::Key::of(req.backup_secret.as_deref())?;
    let new_key = key.save(&mut tx, user.id, credential_id).await?;
    let session = session(&mut tx, user, row.id, &client).await?;
    tx.commit().await?;
    if new_key {
        state.backups.copy();
    }
    Ok(axum::Json(session))
}

/// A passkey's secret, for a backup being restored from the cloud.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenBackup {
    /// From the link that `deploy/restore --azure` prints.
    code: String,
    /// The secret the passkey gives this app (WebAuthn's PRF extension), as
    /// base64url.
    backup_secret: String,
}

/// Open a backup in the cloud with a passkey, for the restore that waits for
/// it. Needs no token: on a new server nobody can sign in before the restore.
#[utoipa::path(
    post,
    path = "/auth/open-backup",
    tag = "auth",
    request_body = OpenBackup,
    responses(
        (status = NO_CONTENT, description = "The restore goes on"),
        (status = NOT_FOUND, description = "No restore waits for this code", body = Problem, content_type = "application/problem+json"),
    ),
)]
async fn open_backup(
    State(state): State<AppState>,
    Json(req): Json<OpenBackup>,
) -> Result<StatusCode, Problem> {
    if state.backups.answer(req.code, req.backup_secret).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Problem::not_found().detail("no restore waits for this link; it was used or expired"))
    }
}

#[cfg(test)]
mod tests;
