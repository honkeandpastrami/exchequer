//! Liveness and version endpoints (design §14). Neither reveals configuration.

use std::sync::LazyLock;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(healthz))
        .routes(routes!(get_version))
}

#[derive(Serialize, ToSchema)]
pub struct Health {
    /// `ok`, or `database unavailable`. Until the database is ready for this
    /// version: `updating`, `update failed` or `version too old`.
    status: &'static str,
}

/// Whether the server is up and can reach its database. Also healthy while it
/// updates the database, and if that fails: restarting it wouldn't help.
#[utoipa::path(
    get,
    path = "/healthz",
    tag = "operations",
    responses(
        (status = OK, body = Health),
        (status = SERVICE_UNAVAILABLE, body = Health),
    ),
)]
async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    match sqlx::query!("SELECT 1 AS ok").fetch_one(&state.pool).await {
        Ok(_) => (StatusCode::OK, Json(Health { status: "ok" })),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Health {
                status: "database unavailable",
            }),
        ),
    }
}

#[derive(Serialize, ToSchema)]
pub struct Version {
    /// Server version.
    version: &'static str,
    /// Newest schema migration built into this server. Backups record it so
    /// a restore can check compatibility (design §14.2).
    schema: i64,
}

/// This server's version, from the repository's git tags (`deploy/version`):
/// the image's `EXCHEQUER_VERSION`, read when the server starts, so a release
/// stamps an image already built instead of compiling it again. Elsewhere,
/// `0.0.0-dev`.
pub fn release() -> &'static str {
    static VERSION: LazyLock<String> = LazyLock::new(|| {
        std::env::var("EXCHEQUER_VERSION")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "0.0.0-dev".to_owned())
    });
    &VERSION
}

/// Server and schema versions.
#[utoipa::path(
    get,
    path = "/version",
    operation_id = "version",
    tag = "operations",
    responses((status = OK, body = Version)),
)]
async fn get_version() -> Json<Version> {
    version()
}

/// Also while the database isn't ready.
pub fn version() -> Json<Version> {
    Json(Version {
        version: release(),
        schema: store::schema_version(),
    })
}
