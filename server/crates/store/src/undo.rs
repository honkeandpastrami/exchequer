//! Undo. An operation is everything one request changed: the
//! audit log entries and deleted rows (kept by triggers, see migration 0032)
//! written in one database transaction, which `xact` names. The history is
//! the recent operations that deleted something, edited a transaction or an
//! opening balance, or committed a staged set; undoing one puts back what it removed. After the undo
//! window, what was kept to undo is erased.

use sqlx::{PgConnection, PgExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

/// One audit log entry of an operation.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: Uuid,
    pub xact: i64,
    pub at: OffsetDateTime,
    /// `create`, `update` or `delete`.
    pub action: String,
    pub entity: String,
    pub entity_id: Uuid,
    /// The token that made it; `None` for the server itself.
    pub token_id: Option<Uuid>,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
}

/// The operations in the history, newest first: made since `since`, that
/// deleted a row, edited a transaction or an opening balance, or committed a
/// staged set, touching `entity_id` if given, and before the operation whose newest entry is
/// `before` if given.
pub async fn operations(
    db: impl PgExecutor<'_>,
    since: OffsetDateTime,
    entity_id: Option<Uuid>,
    before: Option<Uuid>,
    limit: i64,
) -> Result<Vec<(i64, Uuid)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT a.xact, max(a.id::text)::uuid AS "last!"
           FROM audit_log a
           WHERE a.at >= $1
           GROUP BY a.xact
           HAVING (bool_or(a.entity = 'transaction' AND a.action = 'update')
                   OR bool_or(a.entity = 'account' AND a.action = 'update'
                              AND a.before->'opening_balances'
                                  IS DISTINCT FROM a.after->'opening_balances')
                   OR bool_or(a.entity = 'staged_import' AND a.before->>'committed' = 'true')
                   OR a.xact IN (SELECT d.xact FROM deleted_row d))
              AND ($2::uuid IS NULL OR bool_or(a.entity_id = $2))
              AND ($3::uuid IS NULL OR max(a.id::text) < $3::text)
           ORDER BY 2 DESC
           LIMIT $4"#,
        since,
        entity_id,
        before,
        limit,
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.xact, r.last)).collect())
}

/// Every entry of these operations, oldest first; without `rows`, not what a
/// committed set's bank file added (its import batch has that), nor the
/// transactions undoing a set deleted.
pub async fn entries(
    db: impl PgExecutor<'_>,
    xacts: &[i64],
    rows: bool,
) -> Result<Vec<Entry>, sqlx::Error> {
    sqlx::query_as!(
        Entry,
        "WITH staged AS MATERIALIZED (
             SELECT xact, before->>'committed' AS committed, after->>'undone' AS undone,
                    after->>'import_batch_id' AS batch
             FROM audit_log
             WHERE xact = ANY($1) AND entity = 'staged_import')
         SELECT a.id, a.xact, a.at, a.action, a.entity, a.entity_id, a.token_id, a.before, a.after
         FROM audit_log a
         WHERE a.xact = ANY($1)
           AND ($2 OR NOT EXISTS (
                SELECT 1 FROM staged s
                WHERE s.xact = a.xact
                  AND ((s.committed = 'true' AND a.action = 'create'
                        AND (a.after->>'import_batch_id' = s.batch OR a.after->>'source' = 'ofx'))
                       OR (s.undone = 'true' AND a.action = 'delete'
                           AND a.entity = 'transaction'))))
         ORDER BY a.id",
        xacts,
        rows,
    )
    .fetch_all(db)
    .await
}

/// An operation that was undone.
#[derive(Debug, Clone)]
pub struct Undone {
    pub xact: i64,
    /// The operation that undid it.
    pub undo_xact: i64,
    pub at: OffsetDateTime,
    pub token_id: Option<Uuid>,
}

/// Which of these operations were undone, or undid another.
pub async fn undone(db: impl PgExecutor<'_>, xacts: &[i64]) -> Result<Vec<Undone>, sqlx::Error> {
    sqlx::query_as!(
        Undone,
        "SELECT xact, undo_xact, at, token_id FROM undone_op
         WHERE xact = ANY($1) OR undo_xact = ANY($1)",
        xacts,
    )
    .fetch_all(db)
    .await
}

/// Records that `xact` is being undone by the current database transaction.
/// `false` if it already was.
pub async fn mark_undone(
    db: impl PgExecutor<'_>,
    xact: i64,
    token: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "INSERT INTO undone_op (xact, undo_xact, token_id) VALUES ($1, txid_current(), $2)
         ON CONFLICT (xact) DO NOTHING",
        xact,
        token,
    )
    .execute(db)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// The tables whose deleted rows are kept, parents before children (the
/// order to put rows back in), with the statement that puts one back.
macro_rules! restorable {
    ($($table:literal),* $(,)?) => {
        [$(($table, concat!(
            "INSERT INTO \"", $table, "\" SELECT * FROM jsonb_populate_record(NULL::\"",
            $table, "\", $1::jsonb)"
        ))),*]
    };
}
const TABLES: [(&str, &str); 17] = restorable![
    "party",
    "commodity",
    "price",
    "account",
    "account_number",
    "balance_check",
    "category",
    "counterparty",
    "tag",
    "recurring",
    "import_batch",
    "transaction",
    "split",
    "transaction_tag",
    "transaction_external_ref",
    "import_fingerprint",
    "opening_balance",
];

/// Puts back every row the operation `xact` deleted, exactly as it was, and
/// returns `(table, row)` for each. Rows travel as text: parsing them would
/// round decimals through floats. Fails as an insert would: a unique
/// violation if something took its place, a foreign key one if something
/// it refers to is gone.
pub async fn restore_rows(
    db: &mut PgConnection,
    xact: i64,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT table_name, row::text AS "row!" FROM deleted_row WHERE xact = $1 ORDER BY id"#,
        xact
    )
    .fetch_all(&mut *db)
    .await?;
    let mut restored = Vec::with_capacity(rows.len());
    for (table, insert) in TABLES {
        for r in rows.iter().filter(|r| r.table_name == table) {
            sqlx::query(insert).bind(&r.row).execute(&mut *db).await?;
            restored.push((r.table_name.clone(), r.row.clone()));
        }
    }
    Ok(restored)
}

/// `(operation, table)` for each table these operations deleted rows of.
pub async fn deleted_tables(
    db: impl PgExecutor<'_>,
    xacts: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT DISTINCT xact, table_name FROM deleted_row WHERE xact = ANY($1)",
        xacts
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.xact, r.table_name)).collect())
}

/// Erases what was kept to undo changes made before `cutoff`: the deleted
/// rows, the audit log's copies of each entity before and after (who changed
/// what, and when, stays), the record of what was undone, and the rows
/// upgrades changed (which migrations ran, and how much each changed, stays).
pub async fn expire(db: &mut PgConnection, cutoff: OffsetDateTime) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM deleted_row WHERE at < $1", cutoff)
        .execute(&mut *db)
        .await?;
    sqlx::query!(
        "UPDATE audit_log SET before = NULL, after = NULL
         WHERE at < $1 AND (before IS NOT NULL OR after IS NOT NULL)",
        cutoff
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!("DELETE FROM undone_op WHERE at < $1", cutoff)
        .execute(&mut *db)
        .await?;
    sqlx::query!(
        "DELETE FROM upgrade_row r USING upgrade_migration m, upgrade u
         WHERE m.version = r.version AND u.id = m.upgrade_id AND u.at < $1",
        cutoff
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE upgrade SET error = NULL WHERE at < $1 AND error IS NOT NULL",
        cutoff
    )
    .execute(&mut *db)
    .await?;
    Ok(())
}
