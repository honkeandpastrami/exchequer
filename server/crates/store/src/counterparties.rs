//! Counterparties: anyone outside the household (design §3.1).

use sqlx::PgExecutor;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct CounterpartyRow {
    pub id: Uuid,
    pub name: String,
    /// `opening_balances`, `reconciliation` or `cash` for the built-in ones,
    /// known by this, never by name.
    pub system: Option<String>,
    pub version: i64,
}

/// Without the two that adjustments are stored against, which aren't
/// anyone.
pub async fn list(
    db: impl PgExecutor<'_>,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<CounterpartyRow>, sqlx::Error> {
    sqlx::query_as!(
        CounterpartyRow,
        "SELECT id, name, system, version FROM counterparty
         WHERE (system IS NULL OR system = 'cash') AND ($1::uuid IS NULL OR id > $1)
         ORDER BY id LIMIT $2",
        after,
        limit,
    )
    .fetch_all(db)
    .await
}

/// One that [`list`] lists. With `lock`, the row stays locked until the transaction ends.
pub async fn get(
    db: impl PgExecutor<'_>,
    id: Uuid,
    lock: bool,
) -> Result<Option<CounterpartyRow>, sqlx::Error> {
    if lock {
        sqlx::query_as!(
            CounterpartyRow,
            "SELECT id, name, system, version FROM counterparty
             WHERE id = $1 AND (system IS NULL OR system = 'cash') FOR UPDATE",
            id
        )
        .fetch_optional(db)
        .await
    } else {
        sqlx::query_as!(
            CounterpartyRow,
            "SELECT id, name, system, version FROM counterparty
             WHERE id = $1 AND (system IS NULL OR system = 'cash')",
            id
        )
        .fetch_optional(db)
        .await
    }
}

/// Inserts a new counterparty, or renames an existing one (bumping its
/// version). `system` is never set through here.
pub async fn upsert(
    db: impl PgExecutor<'_>,
    id: Uuid,
    name: &str,
) -> Result<CounterpartyRow, sqlx::Error> {
    sqlx::query_as!(
        CounterpartyRow,
        "INSERT INTO counterparty (id, name) VALUES ($1, $2)
         ON CONFLICT (id) DO UPDATE SET name = $2, version = counterparty.version + 1
         RETURNING id, name, system, version",
        id,
        name,
    )
    .fetch_one(db)
    .await
}

/// The built-in Cash.
pub async fn cash(db: impl PgExecutor<'_>) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM counterparty WHERE system = 'cash'")
        .fetch_optional(db)
        .await
}

/// The built-in Opening balances.
pub async fn opening_balances(db: impl PgExecutor<'_>) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM counterparty WHERE system = 'opening_balances'")
        .fetch_optional(db)
        .await
}

/// The built-in Reconciliation.
pub async fn reconciliation(db: impl PgExecutor<'_>) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM counterparty WHERE system = 'reconciliation'")
        .fetch_optional(db)
        .await
}

pub async fn delete(db: impl PgExecutor<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM counterparty WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// Every row whose ID is in `ids` (unknown IDs are skipped).
pub async fn get_many(
    db: impl PgExecutor<'_>,
    ids: &[Uuid],
) -> Result<Vec<CounterpartyRow>, sqlx::Error> {
    sqlx::query_as!(
        CounterpartyRow,
        "SELECT id, name, system, version FROM counterparty WHERE id = ANY($1)",
        ids
    )
    .fetch_all(db)
    .await
}
