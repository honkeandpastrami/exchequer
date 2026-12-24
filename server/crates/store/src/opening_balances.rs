//! Opening balances (design §3.1): what an account held when tracking it
//! started, one per commodity. Each is stored as an adjustment with the
//! built-in Opening balances, tied to its account by `opening_balance`.

use rust_decimal::Decimal;
use sqlx::PgExecutor;
use time::Date;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningRow {
    pub account_id: Uuid,
    pub commodity_id: Uuid,
    /// The commodity's decimals.
    pub precision: i16,
    /// The adjustment that books it.
    pub transaction_id: Uuid,
    pub date: Date,
    /// In the ledger's sign.
    pub quantity: Decimal,
}

/// These accounts' opening balances, oldest first.
pub async fn of(
    db: impl PgExecutor<'_>,
    accounts: &[Uuid],
) -> Result<Vec<OpeningRow>, sqlx::Error> {
    sqlx::query_as!(
        OpeningRow,
        r#"SELECT o.account_id, o.commodity_id, c.precision, o.transaction_id, t.date,
                  (CASE WHEN s.to_account_id IS NULL THEN -s.from_quantity
                        ELSE s.to_quantity END) AS "quantity!"
           FROM opening_balance o
           JOIN commodity c ON c.id = o.commodity_id
           JOIN transaction t ON t.id = o.transaction_id
           JOIN split s ON s.transaction_id = t.id
           WHERE o.account_id = ANY($1)
           ORDER BY t.date, c.code"#,
        accounts,
    )
    .fetch_all(db)
    .await
}

/// Makes a transaction the account's opening balance in the commodity.
pub async fn tie(
    db: impl PgExecutor<'_>,
    account: Uuid,
    commodity: Uuid,
    transaction: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO opening_balance (account_id, commodity_id, transaction_id)
         VALUES ($1, $2, $3)",
        account,
        commodity,
        transaction,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The date of the account's first transaction in any commodity, its opening
/// balances aside.
pub async fn first_transaction(
    db: impl PgExecutor<'_>,
    account: Uuid,
) -> Result<Option<Date>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT min(t.date)
         FROM split s JOIN transaction t ON t.id = s.transaction_id
         WHERE $1 IN (s.from_account_id, s.to_account_id)
           AND NOT EXISTS (SELECT 1 FROM opening_balance o WHERE o.transaction_id = t.id)",
        account,
    )
    .fetch_one(db)
    .await
}
