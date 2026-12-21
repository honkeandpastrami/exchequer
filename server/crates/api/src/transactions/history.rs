//! A transaction's earlier versions, and putting one back (design §3.1).
//! Every create, replace and delete is in the audit log with the
//! transaction before and after it, so the history is the log's entries for
//! the transaction, and any version but the latest is the `before` of some
//! change. Restoring one replaces the transaction (or brings a deleted one
//! back, with its ID, batch and bank rows) and touches nothing else.

use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use ledger::Month;
use serde::{Deserialize, Serialize};
use store::audit::{Action, Logged};
use time::{Date, OffsetDateTime};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::{
    ExternalRef, Kind, Leg, NewSplit, NewTransaction, Transaction, batch_for, check_open, classify,
    duplicate_ref, from_one, normalize, output, respond, to_full,
};
use crate::AppState;
use crate::auth::Principal;
use crate::common::{audit, id_cursor, write_error};
use crate::conventions::{IfMatch, Page, PageParams};
use crate::problem::{Json, Path, Problem, Query};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(history))
        .routes(routes!(restore))
        .routes(routes!(deleted))
}

// ------------------------------------------------------------- Schemas ----

/// A transaction as it was at some point: what the audit log kept of it.
/// Versions recorded before a field existed lack it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TransactionVersion {
    date: Date,
    description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    external_refs: Vec<ExternalRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    import_batch_id: Option<Uuid>,
    splits: Vec<VersionSplit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct VersionSplit {
    from: Leg,
    to: Leg,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purpose_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, pattern = r"^[0-9]{4}-[0-9]{2}$", example = "2026-06")]
    settles: Option<Month>,
    /// What it was then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<Kind>,
}

impl TransactionVersion {
    /// The request that would write this version again.
    fn request(self) -> NewTransaction {
        NewTransaction {
            date: self.date,
            description: self.description,
            notes: self.notes,
            tags: self.tags,
            external_refs: self.external_refs,
            import_batch_id: None,
            splits: self
                .splits
                .into_iter()
                .map(|s| NewSplit {
                    from: s.from,
                    to: s.to,
                    purpose_id: s.purpose_id,
                    category_id: s.category_id,
                    description: s.description,
                    settles: s.settles,
                })
                .collect(),
        }
    }
}

/// Reads a version the audit log kept. `None` if it can't be read: logged,
/// since every version was written by this API.
fn version(id: Uuid, json: Option<&serde_json::Value>) -> Option<TransactionVersion> {
    let json = json?;
    match serde_json::from_value(json.clone()) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(audit_entry = %id, error = %e, "unreadable transaction version");
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeAction {
    Create,
    Update,
    Delete,
}

/// One change to a transaction.
#[derive(Debug, Serialize, ToSchema)]
pub struct TransactionChange {
    /// Pass as `change_id` to restore the transaction as it was before this
    /// change.
    id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    action: ChangeAction,
    /// The user whose token made it; absent for the server itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    /// The transaction before the change; absent for a create.
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<TransactionVersion>,
    /// The transaction after the change; absent for a delete.
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<TransactionVersion>,
}

fn change(l: Logged) -> Result<TransactionChange, Problem> {
    let action = match l.action.as_str() {
        "create" => ChangeAction::Create,
        "update" => ChangeAction::Update,
        "delete" => ChangeAction::Delete,
        _ => return Err(Problem::internal()),
    };
    Ok(TransactionChange {
        id: l.id,
        at: l.at,
        action,
        by: l.user_name,
        before: version(l.id, l.before.as_ref()),
        after: version(l.id, l.after.as_ref()),
    })
}

/// A transaction that's deleted, as it was when it was deleted.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeletedTransaction {
    /// The transaction's ID, which a restore keeps.
    id: Uuid,
    /// The delete: pass as `change_id` to restore the transaction as it was.
    change_id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    deleted_at: OffsetDateTime,
    /// The user whose token deleted it; absent for the server itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    transaction: TransactionVersion,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreRequest {
    /// A change from the transaction's history: the transaction is put back
    /// as it was just before it.
    change_id: Uuid,
}

// ------------------------------------------------------------ Handlers ----

/// A transaction's history: every change to it, newest first, each with the
/// transaction before and after. A deleted transaction has one too.
#[utoipa::path(get, path = "/transactions/{id}/history", tag = "transactions", security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = OK, body = Vec<TransactionChange>),
              (status = NOT_FOUND, description = "No such transaction, now or ever", body = Problem, content_type = "application/problem+json")))]
async fn history(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<axum::Json<Vec<TransactionChange>>, Problem> {
    let mut db = state.pool.acquire().await?;
    let logged = store::audit::history(&mut *db, "transaction", id).await?;
    if logged.is_empty()
        && store::transactions::get(&mut db, id, false)
            .await?
            .is_none()
    {
        return Err(Problem::not_found());
    }
    Ok(axum::Json(
        logged.into_iter().map(change).collect::<Result<_, _>>()?,
    ))
}

/// Put a transaction back as it was before one of its changes: undo an
/// edit, or bring back a deleted transaction with its ID, import batch and
/// bank rows. Nothing else in the ledger changes. Recorded like any edit, so
/// a restore can be undone too.
#[utoipa::path(post, path = "/transactions/{id}/restore", tag = "transactions", security(("bearer" = [])),
    params(("id" = Uuid, Path), ("If-Match" = Option<String>, Header, description = "ETag from your last read; required unless the transaction is deleted")),
    request_body = RestoreRequest,
    responses((status = OK, description = "Restored over the current version", body = Transaction, headers(("ETag" = String))),
              (status = CREATED, description = "A deleted transaction, brought back", body = Transaction, headers(("ETag" = String), ("Location" = String))),
              (status = NOT_FOUND, body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Dated in a closed month, or a duplicate external ref", body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_FAILED, body = Problem, content_type = "application/problem+json"),
              (status = PRECONDITION_REQUIRED, body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, description = "Not a change to this transaction, nothing before it, or the version breaks a rule now (something it refers to is gone)", body = Problem, content_type = "application/problem+json")))]
async fn restore(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<Uuid>,
    if_match: Option<IfMatch>,
    Json(body): Json<RestoreRequest>,
) -> Result<Response, Problem> {
    let mut tx = state.pool.begin().await?;
    // Locked first, so two restores can't both bring it back.
    let current = store::transactions::get(&mut tx, id, true).await?;
    let logged = store::audit::history(&mut *tx, "transaction", id).await?;
    if logged.is_empty() && current.is_none() {
        return Err(Problem::not_found());
    }
    let target = logged
        .iter()
        .find(|l| l.id == body.change_id)
        .ok_or_else(|| Problem::invalid("change_id isn't a change to this transaction"))?;
    if target.before.is_none() {
        return Err(Problem::invalid(
            "that change created the transaction: there's no version before it",
        ));
    }
    let wanted = version(target.id, target.before.as_ref())
        .ok_or_else(|| Problem::invalid("that version can't be read"))?;
    let batch_then = wanted.import_batch_id;
    let req = normalize(wanted.request())?;

    let Some(current) = current else {
        // Deleted: its latest change is the delete, which kept its bank rows.
        let deleted = logged
            .first()
            .filter(|l| l.action == "delete")
            .ok_or_else(Problem::internal)?
            .id;
        check_open(&mut tx, &[req.date]).await?;
        let classified = classify(&mut tx, &req.splits).await?;
        // Back into its batch; if that was undone since, a batch of its own.
        let batch = match batch_then {
            Some(b) if store::import_batches::get(&mut *tx, b).await?.is_some() => b,
            _ => batch_for(&mut tx, principal, None).await?,
        };
        let new_version = store::transactions::upsert(&mut tx, &to_full(id, batch, &req))
            .await
            .map_err(|e| write_error(e, duplicate_ref))?;
        store::transactions::restore_fingerprints(&mut *tx, id, deleted).await?;
        let restored = output(id, new_version, batch, req, classified);
        audit(
            &mut tx,
            principal,
            Action::Create,
            "transaction",
            id,
            None,
            Some(&restored),
        )
        .await?;
        tx.commit().await?;
        let mut res = respond(StatusCode::CREATED, &restored);
        if let Ok(loc) = format!("/api/v1/transactions/{id}").parse() {
            res.headers_mut().insert(header::LOCATION, loc);
        }
        return Ok(res);
    };

    let IfMatch(seen) = if_match.ok_or_else(Problem::if_match_required)?;
    if current.transaction.version != seen {
        return Err(Problem::stale());
    }
    let batch = current.transaction.import_batch_id;
    check_open(&mut tx, &[current.transaction.date, req.date]).await?;
    let before = from_one(&mut tx, current).await?;
    let classified = classify(&mut tx, &req.splits).await?;
    let new_version = store::transactions::upsert(&mut tx, &to_full(id, batch, &req))
        .await
        .map_err(|e| write_error(e, duplicate_ref))?;
    let after = output(id, new_version, batch, req, classified);
    audit(
        &mut tx,
        principal,
        Action::Update,
        "transaction",
        id,
        Some(&before),
        Some(&after),
    )
    .await?;
    tx.commit().await?;
    Ok(respond(StatusCode::OK, &after).into_response())
}

/// The transactions that are deleted, most recently deleted first, each as
/// it was. Restore one with `POST /transactions/{id}/restore`.
#[utoipa::path(get, path = "/deleted-transactions", tag = "transactions", security(("bearer" = [])),
    params(PageParams),
    responses((status = OK, body = Page<DeletedTransaction>),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn deleted(
    State(state): State<AppState>,
    Query(page): Query<PageParams>,
) -> Result<axum::Json<Page<DeletedTransaction>>, Problem> {
    let before = id_cursor(page.cursor.as_deref())?;
    let rows = store::audit::deleted_transactions(&state.pool, before, page.limit() + 1).await?;
    let items = rows
        .into_iter()
        .filter_map(|l| {
            Some(DeletedTransaction {
                transaction: version(l.id, l.before.as_ref())?,
                id: l.entity_id,
                change_id: l.id,
                deleted_at: l.at,
                by: l.user_name,
            })
        })
        .collect();
    Ok(axum::Json(Page::from_rows(items, page.limit(), |d| {
        d.change_id.to_string()
    })))
}
