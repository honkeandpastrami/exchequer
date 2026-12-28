//! What a staged set changes besides its file's rows: at most one row per
//! thing, holding what it will be.

use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ChangeRow {
    /// `account`, `category`…, as the audit log names them.
    pub entity: String,
    pub entity_id: Uuid,
    pub position: i32,
    /// `create`, `update` or `delete`.
    pub action: String,
    /// The API request that makes it; `None` for a delete.
    pub body: Option<Value>,
    /// The version it changes; `None` for a create.
    pub base: Option<i64>,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub omitted: bool,
    /// Why it can't be committed.
    pub problem: Option<String>,
    /// The agent (a suggester) that set it, if no person has since.
    pub agent_id: Option<Uuid>,
    pub confirmed: bool,
}

/// These sets' changes, in the order they were first staged.
pub async fn list(
    db: impl PgExecutor<'_>,
    sets: &[Uuid],
) -> Result<Vec<(Uuid, ChangeRow)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT * FROM staged_change WHERE import_id = ANY($1) ORDER BY import_id, position",
        sets
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.import_id,
                ChangeRow {
                    entity: r.entity,
                    entity_id: r.entity_id,
                    position: r.position,
                    action: r.action,
                    body: r.body,
                    base: r.base,
                    before: r.before,
                    after: r.after,
                    omitted: r.omitted,
                    problem: r.problem,
                    agent_id: r.agent_id,
                    confirmed: r.confirmed,
                },
            )
        })
        .collect())
}

/// Stages a change, replacing the set's other one to the same thing.
pub async fn put(db: impl PgExecutor<'_>, set: Uuid, c: &ChangeRow) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO staged_change (import_id, entity, entity_id, position, action, body, base,
                                    before, after, omitted, problem, agent_id, confirmed)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         ON CONFLICT (import_id, entity, entity_id) DO UPDATE
         SET action = excluded.action, body = excluded.body, base = excluded.base,
             before = excluded.before, after = excluded.after, omitted = excluded.omitted,
             problem = excluded.problem, agent_id = excluded.agent_id,
             confirmed = excluded.confirmed",
        set,
        c.entity,
        c.entity_id,
        c.position,
        c.action,
        c.body,
        c.base,
        c.before,
        c.after,
        c.omitted,
        c.problem,
        c.agent_id,
        c.confirmed,
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn remove(
    db: impl PgExecutor<'_>,
    set: Uuid,
    entity: &str,
    id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM staged_change WHERE import_id = $1 AND entity = $2 AND entity_id = $3",
        set,
        entity,
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Clears what the set's rows say of something it no longer creates.
pub async fn forget(db: impl PgExecutor<'_>, set: Uuid, gone: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!("SELECT forget_staged($1, $2)", gone, set)
        .execute(db)
        .await?;
    Ok(())
}

/// Every staged set with changes of this kind, except one.
pub async fn sets(db: impl PgExecutor<'_>, except: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT DISTINCT import_id FROM staged_change WHERE import_id <> $1 ORDER BY 1",
        except
    )
    .fetch_all(db)
    .await
}
