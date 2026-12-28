//! `/api/v1/parties`. A party's kind is fixed at creation;
//! its name can change.

use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use store::audit::Action;
use store::parties::PartyRow;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::auth::Principal;
use crate::common::{Snapshot, audit, delete_error, id_cursor, valid_name, write_error};
use crate::conventions::{IfMatch, Page, PageParams, etag};
use crate::problem::{Json, Path, Problem, Query};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, delete))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartyKind {
    Household,
    Person,
    Business,
}

impl PartyKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Household => "household",
            Self::Person => "person",
            Self::Business => "business",
        }
    }

    fn parse(s: &str) -> Result<Self, Problem> {
        match s {
            "household" => Ok(Self::Household),
            "person" => Ok(Self::Person),
            "business" => Ok(Self::Business),
            _ => Err(Problem::internal()),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Party {
    id: Uuid,
    name: String,
    kind: PartyKind,
    #[serde(skip)]
    version: i64,
}

impl TryFrom<PartyRow> for Party {
    type Error = Problem;
    fn try_from(r: PartyRow) -> Result<Self, Problem> {
        Ok(Self {
            id: r.id,
            name: r.name,
            kind: PartyKind::parse(&r.kind)?,
            version: r.version,
        })
    }
}

/// The party with its ETag.
fn respond(status: StatusCode, party: &Party) -> Response {
    (status, etag(party.version), axum::Json(party)).into_response()
}

/// As the API shows it now, and its version; `None` if there's none.
pub(crate) async fn snapshot(db: &mut PgConnection, id: Uuid) -> Result<Option<Snapshot>, Problem> {
    let Some(row) = store::parties::get(&mut *db, id, false).await? else {
        return Ok(None);
    };
    let item = Party::try_from(row)?;
    Snapshot::of(&item, item.version).map(Some)
}

/// Creates one as `id`, with every check a `POST` makes, and records it.
pub(crate) async fn create_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    req: NewParty,
) -> Result<Party, Problem> {
    let name = valid_name(&req.name)?;
    let row = store::parties::insert(&mut *db, id, name, req.kind.as_str())
        .await
        .map_err(|e| {
            write_error(e, || {
                if req.kind == PartyKind::Household {
                    "a household already exists, or the name is taken".to_owned()
                } else {
                    format!("a party named {name:?} already exists")
                }
            })
        })?;
    let party = Party::try_from(row)?;
    audit(
        &mut *db,
        principal,
        Action::Create,
        "party",
        party.id,
        None,
        Some(&party),
    )
    .await?;
    Ok(party)
}

/// Changes `id` from this version, with every check a `PATCH` makes, and
/// records it.
pub(crate) async fn update_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
    req: PartyUpdate,
) -> Result<Party, Problem> {
    let before = store::parties::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    if before.version != version {
        return Err(Problem::stale());
    }
    let before = Party::try_from(before)?;
    let name = match &req.name {
        Some(n) => valid_name(n)?,
        None => &before.name,
    };
    let row = store::parties::update(&mut *db, id, name)
        .await
        .map_err(|e| write_error(e, || format!("a party named {name:?} already exists")))?;
    let after = Party::try_from(row)?;
    audit(
        &mut *db,
        principal,
        Action::Update,
        "party",
        id,
        Some(&before),
        Some(&after),
    )
    .await?;
    Ok(after)
}

/// Deletes `id` at this version, with every check a `DELETE` makes, and
/// records it.
pub(crate) async fn delete_in(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: i64,
) -> Result<(), Problem> {
    let before = store::parties::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    if before.version != version {
        return Err(Problem::stale());
    }
    store::parties::delete(&mut *db, id)
        .await
        .map_err(delete_error)?;
    let before = Party::try_from(before)?;
    audit(
        &mut *db,
        principal,
        Action::Delete,
        "party",
        id,
        Some(&before),
        None,
    )
    .await?;
    Ok(())
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewParty {
    name: String,
    kind: PartyKind,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PartyUpdate {
    name: Option<String>,
}

/// List parties.
#[utoipa::path(get, path = "/parties", tag = "parties", security(("bearer" = [])),
    params(PageParams),
    responses((status = OK, body = Page<Party>)))]
async fn list(
    State(state): State<AppState>,
    Query(page): Query<PageParams>,
) -> Result<axum::Json<Page<Party>>, Problem> {
    let after = id_cursor(page.cursor.as_deref())?;
    let rows = store::parties::list(&state.pool, after, page.limit() + 1).await?;
    let parties = rows
        .into_iter()
        .map(Party::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(axum::Json(Page::from_rows(parties, page.limit(), |p| {
        p.id.to_string()
    })))
}

/// Get one party.
#[utoipa::path(get, path = "/parties/{id}", tag = "parties", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = Party, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json")))]
async fn get(State(state): State<AppState>, Path(id): Path<Uuid>) -> Result<Response, Problem> {
    let row = store::parties::get(&state.pool, id, false)
        .await?
        .ok_or_else(Problem::not_found)?;
    Ok(respond(StatusCode::OK, &Party::try_from(row)?))
}

/// Create a party. There can be only one household.
#[utoipa::path(post, path = "/parties", tag = "parties", security(("bearer" = [])),
    request_body = NewParty,
    responses((status = CREATED, body = Party, headers(("ETag" = String), ("Location" = String))),
              (status = CONFLICT, body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn create(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Json(req): Json<NewParty>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let party = create_in(&mut tx, principal, Uuid::now_v7(), req).await?;
    tx.commit().await?;
    let mut res = respond(StatusCode::CREATED, &party);
    if let Ok(loc) = format!("/api/v1/parties/{}", party.id).parse() {
        res.headers_mut().insert(header::LOCATION, loc);
    }
    Ok(res)
}

/// Rename a party.
#[utoipa::path(patch, path = "/parties/{id}", tag = "parties", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    request_body = PartyUpdate,
    responses((status = OK, body = Party, headers(("ETag" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_FAILED, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_REQUIRED, body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn update(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(req): Json<PartyUpdate>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    let after = update_in(&mut tx, principal, id, version, req).await?;
    tx.commit().await?;
    Ok(respond(StatusCode::OK, &after))
}

/// Delete a party nothing refers to.
#[utoipa::path(delete, path = "/parties/{id}", tag = "parties", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "ETag from your last read")),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Still in use", body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_FAILED, body = Problem, content_type = "application/problem+json")))]
async fn delete(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> Result<StatusCode, Problem> {
    let mut tx = state.pool.begin().await?;
    delete_in(&mut tx, principal, id, version).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
