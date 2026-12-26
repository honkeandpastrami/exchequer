//! `/api/v1/upgrades`: the migrations that ran on this database, what each
//! changed, and the upgrades that failed (design §14.3).

use std::collections::BTreeMap;

use axum::extract::State;
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::adjustments::Stored;
use crate::problem::{Path, Problem, Query};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(upgrades))
        .routes(routes!(upgrade_rows))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RowAction {
    Add,
    Change,
    Delete,
    /// A column or table was dropped: these were its values.
    Drop,
}

/// How many rows of a table a migration changed one way.
#[derive(Debug, Serialize, ToSchema)]
pub struct RowCount {
    table: String,
    action: RowAction,
    count: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Migration {
    version: i64,
    description: String,
    /// Absent if it ran before changes were recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<Vec<RowCount>>,
}

/// A release's changes to the database, made together when it first started.
#[derive(Debug, Serialize, ToSchema)]
pub struct Upgrade {
    id: i64,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    release: String,
    /// It changed nothing: the database stayed as it was.
    failed: bool,
    /// Why it failed; erased after the undo window.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// How many times in a row it failed this way.
    attempts: i32,
    /// The backup made before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<String>,
    migrations: Vec<Migration>,
    /// Whether `/upgrades/{id}/rows` has anything: the rows are erased after
    /// the undo window.
    has_rows: bool,
}

/// The transaction a changed row is or belongs to, as it is now.
#[derive(Debug, Serialize, ToSchema)]
pub struct RowTransaction {
    id: Uuid,
    date: Date,
    description: String,
}

/// One row a migration changed, by its columns in the database; numbers are
/// decimal strings. A `split` that is an opening balance or a reconciliation
/// has `adjustment` (which of them), `account_id`, `commodity_id` and a signed
/// `amount` instead of its two sides.
#[derive(Debug, Serialize, ToSchema)]
pub struct UpgradeRow {
    id: i64,
    /// The migration.
    version: i64,
    table: String,
    action: RowAction,
    /// Its primary key, before the change.
    #[schema(value_type = Object)]
    key: serde_json::Value,
    /// Its values before; for a change, only those that changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    before: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    after: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transaction: Option<RowTransaction>,
}

/// One page of the rows an upgrade changed, in the order it changed them.
#[derive(Debug, Serialize, ToSchema)]
pub struct UpgradeRowPage {
    items: Vec<UpgradeRow>,
    /// Pass as `cursor` to get the next page; absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RowParams {
    /// Items per page (default 50, max 200).
    limit: Option<u32>,
    /// `next_cursor` from the previous page. Opaque.
    cursor: Option<String>,
}

/// Every upgrade that changed the database, and every one that failed,
/// newest first.
#[utoipa::path(get, path = "/upgrades", tag = "history", security(("bearer" = [])),
    responses((status = OK, body = Vec<Upgrade>)))]
async fn upgrades(State(state): State<AppState>) -> Result<axum::Json<Vec<Upgrade>>, Problem> {
    let mut db = state.pool.acquire().await?;
    let mut ran = store::upgrade::migrations(&mut *db).await?;
    let all = store::upgrade::upgrades(&mut *db).await?;
    all.into_iter()
        .map(|u| {
            let migrations = ran
                .extract_if(.., |m| m.upgrade_id == u.id)
                .map(|m| {
                    Ok(Migration {
                        version: m.version,
                        description: m.description,
                        rows: m.counts.map(counts).transpose()?,
                    })
                })
                .collect::<Result<_, Problem>>()?;
            Ok(Upgrade {
                id: u.id,
                at: u.at,
                release: u.release,
                failed: u.failed,
                error: u.error,
                attempts: u.attempts,
                backup: u.backup,
                migrations,
                has_rows: u.has_rows,
            })
        })
        .collect::<Result<_, Problem>>()
        .map(axum::Json)
}

fn counts(v: serde_json::Value) -> Result<Vec<RowCount>, Problem> {
    let tables: BTreeMap<String, BTreeMap<RowAction, i64>> =
        serde_json::from_value(v).map_err(|_| Problem::internal())?;
    Ok(tables
        .into_iter()
        .flat_map(|(table, actions)| {
            actions.into_iter().map(move |(action, count)| RowCount {
                table: table.clone(),
                action,
                count,
            })
        })
        .collect())
}

/// Every row an upgrade added, changed or deleted, with its old and new
/// values. Erased after the undo window.
#[utoipa::path(get, path = "/upgrades/{id}/rows", tag = "history", security(("bearer" = [])),
    params(("id" = i64, Path), RowParams),
    responses((status = OK, body = UpgradeRowPage),
              (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json")))]
async fn upgrade_rows(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(p): Query<RowParams>,
) -> Result<axum::Json<UpgradeRowPage>, Problem> {
    let after = p
        .cursor
        .as_deref()
        .map_or(Ok(0), str::parse)
        .map_err(|_| Problem::invalid("invalid cursor"))?;
    let limit = p.limit.unwrap_or(50).clamp(1, 200) as usize;
    let mut db = state.pool.acquire().await?;
    let mut rows = store::upgrade::changed_rows(&mut *db, id, after, limit as i64 + 1).await?;
    let stored = Stored::load(&mut db).await?;
    for r in rows.iter_mut().filter(|r| r.table_name == "split") {
        for v in [&mut r.before, &mut r.after].into_iter().flatten() {
            if let Some(columns) = v.as_object_mut() {
                stored.update_row(columns);
            }
        }
    }
    let more = rows.len() > limit;
    rows.truncate(limit);
    Ok(axum::Json(UpgradeRowPage {
        next_cursor: rows.last().filter(|_| more).map(|r| r.id.to_string()),
        items: rows
            .into_iter()
            .map(|r| {
                Ok(UpgradeRow {
                    id: r.id,
                    version: r.version,
                    table: r.table_name,
                    action: serde_json::from_value(r.action.into())
                        .map_err(|_| Problem::internal())?,
                    key: r.key,
                    before: r.before,
                    after: r.after,
                    transaction: match (r.transaction_id, r.date, r.description) {
                        (Some(id), Some(date), Some(description)) => Some(RowTransaction {
                            id,
                            date,
                            description,
                        }),
                        _ => None,
                    },
                })
            })
            .collect::<Result<_, Problem>>()?,
    }))
}
