//! `/api/v1/history`: undo. The history is the recent operations (everything
//! one request changed) that deleted something, edited a transaction or an
//! opening balance, or committed a staged set, newest first. Undoing one
//! puts back what it removed; a set's is undone whole. For `AppState::undo_days`;
//! then `expire` erases what was kept to undo it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, Ordering};

use axum::Extension;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use store::audit::Action;
use store::undo::Entry;
use time::{Duration, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::adjustments::Stored;
use crate::auth::Principal;
use crate::common::{Actors, Who, audit, write_error};
use crate::jobs::{self, JobPhase};
use crate::opening_balances::{self as openings, OpeningBalance};
use crate::problem::{Path, Problem, Query};
use crate::staging::changes as staged;
use crate::transactions::history as transactions;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(undo))
}

/// What a delete of each of these keeps, so it can be undone.
const KEPT: [&str; 11] = [
    "party",
    "commodity",
    "price",
    "account",
    "balance_check",
    "category",
    "counterparty",
    "tag",
    "recurring",
    "import_batch",
    "transaction",
];

// ------------------------------------------------------------- Schemas ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeAction {
    Create,
    Update,
    Delete,
}

/// One thing an operation changed.
#[derive(Debug, Serialize, ToSchema)]
pub struct Change {
    action: ChangeAction,
    /// What was changed: `transaction`, `account`, `category`…
    entity: String,
    entity_id: Uuid,
    /// As the API showed it before; absent for a create.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    before: Option<serde_json::Value>,
    /// As the API showed it after; absent for a delete.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    after: Option<serde_json::Value>,
}

/// An undo, done or of another operation.
#[derive(Debug, Serialize, ToSchema)]
pub struct UndoneBy {
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    #[serde(flatten)]
    who: Who,
}

/// Everything one request changed.
#[derive(Debug, Serialize, ToSchema)]
pub struct Operation {
    /// Pass to `POST /history/{id}/undo`.
    id: i64,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    #[serde(flatten)]
    who: Who,
    /// For a committed set: who started it.
    #[serde(skip_serializing_if = "Option::is_none")]
    uploaded: Option<Who>,
    /// In the order they were made. A committed set's has the `staged_import`:
    /// `after` has its file's import batch, which has what the file added.
    changes: Vec<Change>,
    /// Whether `undo` can put it back now.
    undoable: bool,
    /// Why it can't be undone, when it can't.
    #[serde(skip_serializing_if = "Option::is_none")]
    not_undoable: Option<String>,
    /// It was undone.
    #[serde(skip_serializing_if = "Option::is_none")]
    undone: Option<UndoneBy>,
    /// It is the undo of this operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    undoes: Option<i64>,
}

/// One page of the history, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct OperationPage {
    items: Vec<Operation>,
    /// Pass as `cursor` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    /// How many days an operation can be undone.
    undo_days: u32,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HistoryParams {
    /// Only operations that changed this (a transaction, an account…).
    entity_id: Option<Uuid>,
    /// Items per page (default 50, max 200).
    limit: Option<u32>,
    /// `next_cursor` from the previous page. Opaque.
    cursor: Option<String>,
}

fn action(a: &str) -> Result<ChangeAction, Problem> {
    match a {
        "create" => Ok(ChangeAction::Create),
        "update" => Ok(ChangeAction::Update),
        "delete" => Ok(ChangeAction::Delete),
        _ => Err(Problem::internal()),
    }
}

/// Every entry of these operations (without `rows`, not what a committed
/// set's file added), its transactions in the form the API
/// has now.
async fn entries(db: &mut PgConnection, xacts: &[i64], rows: bool) -> Result<Vec<Entry>, Problem> {
    let mut entries = store::undo::entries(&mut *db, xacts, rows).await?;
    let stored = Stored::load(db).await?;
    for e in entries.iter_mut().filter(|e| e.entity == "transaction") {
        for t in [&mut e.before, &mut e.after].into_iter().flatten() {
            stored.update_snapshot(t);
        }
    }
    Ok(entries)
}

/// Whether this is a staged set being committed.
fn commits_set(e: &Entry) -> bool {
    e.entity == "staged_import" && e.before.as_ref().is_some_and(|b| b["committed"] == true)
}

/// Whether this is a committed set being undone.
fn undoes_set(e: &Entry) -> bool {
    e.entity == "staged_import" && e.after.as_ref().is_some_and(|a| a["undone"] == true)
}

/// Whether an operation deleted a balance check and nothing but its
/// reconciliation with it.
fn deletes_check(entries: &[Entry]) -> bool {
    entries.iter().any(|e| e.entity == "balance_check")
        && entries.iter().all(|e| {
            e.action == "delete" && matches!(e.entity.as_str(), "balance_check" | "transaction")
        })
}

/// Why an operation can't be undone, given what it deleted rows of; `None`
/// if it can.
fn blocker(entries: &[Entry], deleted: &[&str]) -> Option<String> {
    let fine = |e: &Entry| match (e.action.as_str(), e.entity.as_str()) {
        (_, "transaction") | ("create", "recurring") => true,
        ("delete", entity) => KEPT.contains(&entity),
        // Removing one of an account's numbers, or a change to its opening
        // balances alone.
        ("update", "account") => {
            deleted.contains(&"account_number") || opening_balances(e).is_some()
        }
        _ => false,
    };
    // Adjustments are a balance check's to make and remove.
    let adjusts = |e: &Entry| {
        e.entity == "transaction"
            && [&e.before, &e.after]
                .into_iter()
                .flatten()
                .any(|t| t["adjustment"].is_object())
    };
    if entries.iter().any(commits_set) {
        None
    } else if entries.iter().any(undoes_set) {
        Some("it undid a whole set".to_owned())
    } else if entries.iter().any(adjusts) && !deletes_check(entries) {
        Some("it changed an adjustment: reconcile or undo the balance check instead".to_owned())
    } else if entries.iter().all(fine) {
        None
    } else {
        Some("it also changed things that can't be undone here".to_owned())
    }
}

/// An account's opening balances before and after a change to them alone.
fn opening_balances(e: &Entry) -> Option<[Vec<OpeningBalance>; 2]> {
    if (e.action.as_str(), e.entity.as_str()) != ("update", "account") {
        return None;
    }
    let [mut before, mut after] = [&e.before, &e.after].map(Clone::clone);
    let take = |v: &mut Option<serde_json::Value>| {
        let list = v.as_mut()?.as_object_mut()?.remove("opening_balances")?;
        serde_json::from_value::<Vec<OpeningBalance>>(list).ok()
    };
    let lists = [take(&mut before)?, take(&mut after)?];
    (lists[0] != lists[1] && before == after).then_some(lists)
}

fn since(state: &AppState) -> OffsetDateTime {
    OffsetDateTime::now_utc() - Duration::days(i64::from(state.undo_days))
}

// ------------------------------------------------------------ Handlers ----

/// The history: recent operations that deleted something, edited a
/// transaction or an opening balance, or committed a staged set, newest first,
/// each with who did it, everything it changed and whether it can be undone.
/// Operations older than the undo window aren't listed.
#[utoipa::path(get, path = "/history", tag = "history", security(("bearer" = [])),
    params(HistoryParams),
    responses((status = OK, body = OperationPage),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn list(
    State(state): State<AppState>,
    Query(p): Query<HistoryParams>,
) -> Result<axum::Json<OperationPage>, Problem> {
    let before = p
        .cursor
        .as_deref()
        .map(|c| Uuid::try_parse(c).map_err(|_| Problem::invalid("invalid cursor")))
        .transpose()?;
    let limit = i64::from(p.limit.unwrap_or(50).clamp(1, 200));
    let mut db = state.pool.acquire().await?;
    let mut ops =
        store::undo::operations(&mut *db, since(&state), p.entity_id, before, limit + 1).await?;
    let more = ops.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    ops.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let xacts: Vec<i64> = ops.iter().map(|(x, _)| *x).collect();
    let entries = entries(&mut db, &xacts, false).await?;
    let deleted = store::undo::deleted_tables(&mut *db, &xacts).await?;
    let undone = store::undo::undone(&mut *db, &xacts).await?;
    let commits: Vec<Uuid> = entries
        .iter()
        .filter(|e| commits_set(e))
        .map(|e| e.entity_id)
        .collect();
    let uploaders = store::imports::uploaders(&mut *db, &commits).await?;
    let tokens = entries.iter().map(|e| e.token_id);
    let tokens = tokens
        .chain(undone.iter().map(|u| u.token_id))
        .chain(uploaders.iter().map(|(_, t)| *t));
    let actors = Actors::load(&mut db, tokens).await?;
    let items = xacts
        .iter()
        .map(|&xact| {
            let mine: Vec<Entry> = entries.iter().filter(|e| e.xact == xact).cloned().collect();
            let tables: Vec<&str> = deleted
                .iter()
                .filter(|(x, _)| *x == xact)
                .map(|(_, t)| t.as_str())
                .collect();
            let first = mine.first().ok_or_else(Problem::internal)?;
            let done = undone.iter().find(|u| u.xact == xact);
            let not_undoable = if done.is_some() {
                Some("it was undone".to_owned())
            } else {
                blocker(&mine, &tables)
            };
            Ok(Operation {
                id: xact,
                at: first.at,
                who: actors.who(first.token_id),
                uploaded: mine.iter().find(|e| commits_set(e)).map(|e| {
                    let found = uploaders.iter().find(|(i, _)| *i == e.entity_id);
                    actors.who(found.and_then(|(_, t)| *t))
                }),
                undoable: not_undoable.is_none(),
                not_undoable,
                undone: done.map(|u| UndoneBy {
                    at: u.at,
                    who: actors.who(u.token_id),
                }),
                undoes: undone.iter().find(|u| u.undo_xact == xact).map(|u| u.xact),
                changes: mine
                    .into_iter()
                    .map(|e| {
                        Ok(Change {
                            action: action(&e.action)?,
                            entity: e.entity,
                            entity_id: e.entity_id,
                            before: e.before,
                            after: e.after,
                        })
                    })
                    .collect::<Result<_, Problem>>()?,
            })
        })
        .collect::<Result<Vec<_>, Problem>>()?;
    Ok(axum::Json(OperationPage {
        next_cursor: if more {
            ops.last().map(|(_, last)| last.to_string())
        } else {
            None
        },
        items,
        undo_days: state.undo_days,
    }))
}

/// Undo an operation: put back everything it deleted (with what went with
/// it, such as a transaction's splits and bank rows) and every transaction
/// or opening balance it edited, as they were. A committed set is undone
/// whole, what it created and its bank file included. All or nothing; refused if
/// something changed since in a way that would be lost, or if what it put
/// back now breaks a rule (a closed month, something it refers to deleted
/// since). The undo is recorded like any change.
#[utoipa::path(post, path = "/history/{id}/undo", tag = "history", security(("bearer" = [])),
    params(("id" = i64, Path)),
    responses((status = NO_CONTENT),
              (status = NOT_FOUND, description = "No such operation in the undo window", body = Problem, content_type = "application/problem+json"),
              (status = CONFLICT, description = "Already undone, changed since, something took its place, a balance check it would break, or a closed month", body = Problem, content_type = "application/problem+json"),
              (status = UNPROCESSABLE_ENTITY, description = "Can't be undone, or what it puts back breaks a rule now", body = Problem, content_type = "application/problem+json")))]
async fn undo(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Problem> {
    let _held = crate::staging::hold(&state, principal);
    let mut tx = state.pool.begin().await?;
    let entries = entries(&mut tx, &[id], true).await?;
    let first = entries.first().ok_or_else(Problem::not_found)?;
    if first.at < since(&state) {
        return Err(Problem::not_found());
    }
    let deleted = store::undo::deleted_tables(&mut *tx, &[id]).await?;
    let tables: Vec<&str> = deleted.iter().map(|(_, t)| t.as_str()).collect();
    if let Some(why) = blocker(&entries, &tables) {
        return Err(Problem::invalid(format!("can't be undone: {why}")));
    }
    let token = principal.actor().map(|t| *t.as_uuid());
    if !store::undo::mark_undone(&mut *tx, id, token).await? {
        return Err(Problem::conflict("already undone"));
    }
    if let Some(set) = entries.iter().find(|e| commits_set(e)) {
        store::imports::lock_all(&mut *tx).await?;
        undo_set(&mut tx, &state, principal, set, &entries).await?;
        tx.commit().await?;
        return Ok(StatusCode::NO_CONTENT);
    }

    // What its transactions paid, before they pay it again.
    let deleted = |e: &Entry| (e.action.as_str(), e.entity.as_str()) == ("delete", "recurring");
    let restored = if entries.iter().any(deleted) {
        Some(restore(&mut tx, id).await?)
    } else {
        None
    };

    // Transactions it created or edited, newest change first.
    for e in entries.iter().rev().filter(|e| e.entity == "transaction") {
        match e.action.as_str() {
            "update" => {
                unchanged(&mut tx, e).await?;
                let before = e.before.as_ref().ok_or_else(Problem::internal)?;
                transactions::put_back(&mut tx, principal, e.entity_id, before).await?;
            }
            "create" => {
                unchanged(&mut tx, e).await?;
                crate::transactions::delete_one(&mut tx, principal, e.entity_id).await?;
            }
            _ => {}
        }
    }

    // A check comes back with its reconciliation, if that still fits.
    if deletes_check(&entries) && entries.iter().any(|e| e.entity == "transaction") {
        for e in entries.iter().filter(|e| e.entity == "balance_check") {
            let before = e.before.as_ref().ok_or_else(Problem::internal)?;
            crate::balance_checks::check_restorable(&mut tx, before).await?;
        }
    }

    // Opening balances it changed: what it removed is put back below.
    let mut reopened = Vec::new();
    for e in &entries {
        let Some([before, after]) = opening_balances(e) else {
            continue;
        };
        store::accounts::get(&mut *tx, e.entity_id, true)
            .await?
            .ok_or_else(|| Problem::conflict("the account was deleted since: undo that first"))?;
        let now = crate::accounts::current(&mut tx, e.entity_id).await?;
        if now.opening_balances() != after {
            return Err(Problem::conflict(
                "the opening balance changed since: undo the later change first",
            ));
        }
        let kind = now.kind();
        openings::check(&mut tx, e.entity_id, kind, &before).await?;
        reopened.push((e.entity_id, kind, before));
    }

    // What it deleted.
    let back = match restored {
        Some(back) => back,
        None => restore(&mut tx, id).await?,
    };
    for t in back {
        transactions::restored(&mut tx, principal, t).await?;
    }
    for (account, kind, before) in &reopened {
        openings::set(&mut tx, principal, *account, kind, before).await?;
    }
    for e in &entries {
        match (e.action.as_str(), e.entity.as_str()) {
            ("delete", entity) if entity != "transaction" => {
                audit(
                    &mut tx,
                    principal,
                    Action::Create,
                    entity,
                    e.entity_id,
                    None,
                    e.before.as_ref(),
                )
                .await?;
            }
            // What it matched is put back above.
            ("create", "recurring") => {
                crate::recurring::undo_create(&mut tx, principal, e.entity_id).await?;
            }
            ("update", "account") => {
                store::accounts::touch(&mut *tx, e.entity_id).await?;
                audit(
                    &mut tx,
                    principal,
                    Action::Update,
                    "account",
                    e.entity_id,
                    e.after.as_ref(),
                    e.before.as_ref(),
                )
                .await?;
            }
            _ => {}
        }
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Puts back every row an operation deleted, and returns the transactions
/// among them.
async fn restore(db: &mut PgConnection, xact: i64) -> Result<Vec<Uuid>, Problem> {
    let rows = store::undo::restore_rows(db, xact)
        .await
        .map_err(|e| {
            write_error(e, || {
                "something with the same name or number was added since".to_owned()
            })
        })
        .map_err(|p| match p.status {
            422 => Problem::invalid("something it refers to was deleted since: undo that first"),
            _ => p,
        })?;
    rows.iter()
        .filter(|(table, _)| table == "transaction")
        .map(|(_, row)| {
            serde_json::from_str::<serde_json::Value>(row)
                .ok()
                .and_then(|r| r["id"].as_str().and_then(|s| Uuid::try_parse(s).ok()))
                .ok_or_else(Problem::internal)
        })
        .collect()
}

/// Undoes a committed set: what it made and edited, last first, what it
/// deleted, and what it recorded of its bank file.
async fn undo_set(
    db: &mut PgConnection,
    state: &AppState,
    principal: Principal,
    set: &Entry,
    entries: &[Entry],
) -> Result<(), Problem> {
    let made: Vec<&Entry> = entries
        .iter()
        .rev()
        .filter(|e| e.action != "delete")
        .collect();
    // Of what it changed twice, what it left is the last.
    let mut checked = HashSet::new();
    jobs::phase(JobPhase::Undoing, made.len()).await;
    for e in &made {
        if checked.insert((&e.entity, e.entity_id)) {
            staged::unchanged(db, e).await?;
        }
    }
    let back = restore(db, set.xact).await?;
    for e in &made {
        staged::undo(db, principal, e, state.today()).await?;
        jobs::step(1).await;
    }
    store::imports::forget_recorded(db, set.xact).await?;
    let batch = set
        .after
        .as_ref()
        .and_then(|a| a["import_batch_id"].as_str());
    if let Some(batch) = batch.and_then(|b| Uuid::try_parse(b).ok()) {
        store::import_batches::delete(&mut *db, batch).await?;
    }
    for t in back {
        transactions::restored(db, principal, t).await?;
    }
    for e in entries.iter().filter(|e| e.action == "delete") {
        if !matches!(e.entity.as_str(), "transaction" | "staged_import") {
            let (id, was) = (e.entity_id, e.before.as_ref());
            audit(db, principal, Action::Create, &e.entity, id, None, was).await?;
        }
    }
    let was = set.before.as_ref().ok_or_else(Problem::internal)?;
    let undone = json!({ "title": was["title"], "file_name": was["file_name"], "undone": true });
    let (action, id) = (Action::Update, set.entity_id);
    audit(
        db,
        principal,
        action,
        "staged_import",
        id,
        None,
        Some(&undone),
    )
    .await?;
    crate::staging::refresh_others(db, state, principal, id).await
}

/// Refuses to undo a change to a transaction that has changed since: the
/// later change would be lost.
async fn unchanged(db: &mut PgConnection, e: &Entry) -> Result<(), Problem> {
    let now = transactions::current(&mut *db, e.entity_id).await?;
    if now.as_ref() == e.after.as_ref() {
        Ok(())
    } else {
        Err(Problem::conflict(
            "the transaction changed since: undo the later change first",
        ))
    }
}

/// When the undo window was last enforced, in seconds since the epoch.
static EXPIRED_AT: AtomicI64 = AtomicI64::new(0);

/// Middleware: erases what was kept to undo changes older than the undo
/// window, at most hourly, on a request that changes something (there is
/// no cron).
pub async fn expire(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if req.method() != Method::GET {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let last = EXPIRED_AT.load(Ordering::Relaxed);
        if now - last >= 3600
            && EXPIRED_AT
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let cutoff = since(&state);
            let done = async {
                let mut db = state.pool.acquire().await?;
                store::undo::expire(&mut db, cutoff).await
            }
            .await;
            if let Err(e) = done {
                tracing::warn!(error = %e, "expiring undo data failed");
                EXPIRED_AT.store(last, Ordering::Relaxed);
            }
        }
    }
    next.run(req).await
}
