//! What's expected again and again, and the transactions that paid it.

use rust_decimal::Decimal;
use sqlx::{PgConnection, PgExecutor};
use time::Date;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecurringRow {
    pub id: Uuid,
    pub name: String,
    /// `expense` or `income`.
    pub kind: String,
    pub commodity_id: Uuid,
    pub amount: Decimal,
    pub amount_from: Date,
    /// Those set before `amount`, oldest first, and from when.
    pub past_amounts: Vec<Decimal>,
    pub past_amounts_from: Vec<Date>,
    pub every: i16,
    /// `day`, `week`, `month` or `year`.
    pub unit: String,
    pub first_due: Date,
    pub ends: Option<Date>,
    pub counterparty_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    pub purpose_id: Option<Uuid>,
    pub version: i64,
}

impl RecurringRow {
    /// Every amount set, and from when, oldest first.
    #[must_use]
    pub fn amounts(&self) -> Vec<(Date, Decimal)> {
        let past = self.past_amounts_from.iter().zip(&self.past_amounts);
        past.map(|(from, amount)| (*from, *amount))
            .chain([(self.amount_from, self.amount)])
            .collect()
    }

    /// Expects `amount` from this day on, whatever was set for later. What was
    /// set for before it stays.
    pub fn set_amount(&mut self, amount: Decimal, from: Date) {
        if (amount, from) == (self.amount, self.amount_from) {
            return;
        }
        let mut past = self.amounts();
        past.retain(|(f, _)| *f < from);
        (self.past_amounts_from, self.past_amounts) = past.into_iter().unzip();
        (self.amount, self.amount_from) = (amount, from);
    }
}

/// All of them, by name; or only `ids`.
pub async fn list(
    db: impl PgExecutor<'_>,
    ids: Option<&[Uuid]>,
) -> Result<Vec<RecurringRow>, sqlx::Error> {
    sqlx::query_as!(
        RecurringRow,
        r#"SELECT id, name, kind, commodity_id, amount, amount_from,
                  past_amounts AS "past_amounts: Vec<Decimal>", past_amounts_from, every, unit,
                  first_due, ends, counterparty_id, category_id, purpose_id, version
           FROM recurring WHERE $1::uuid[] IS NULL OR id = ANY($1) ORDER BY lower(name), id"#,
        ids
    )
    .fetch_all(db)
    .await
}

/// Locked until the transaction ends.
pub async fn lock(db: &mut PgConnection, id: Uuid) -> Result<Option<RecurringRow>, sqlx::Error> {
    sqlx::query!("SELECT id FROM recurring WHERE id = $1 FOR UPDATE", id)
        .fetch_optional(&mut *db)
        .await?;
    Ok(list(db, Some(&[id])).await?.pop())
}

/// Inserts a new one, or replaces an existing one (bumping its version).
/// `r.version` isn't read.
pub async fn upsert(db: &mut PgConnection, r: &RecurringRow) -> Result<RecurringRow, sqlx::Error> {
    sqlx::query!(
        "INSERT INTO recurring (id, name, kind, commodity_id, amount, amount_from, every, unit,
                                first_due, ends, counterparty_id, category_id, purpose_id,
                                past_amounts, past_amounts_from)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
         ON CONFLICT (id) DO UPDATE
         SET name = $2, kind = $3, commodity_id = $4, amount = $5, amount_from = $6, every = $7,
             unit = $8, first_due = $9, ends = $10, counterparty_id = $11, category_id = $12,
             purpose_id = $13, past_amounts = $14, past_amounts_from = $15,
             version = recurring.version + 1",
        r.id,
        r.name,
        r.kind,
        r.commodity_id,
        r.amount,
        r.amount_from,
        r.every,
        r.unit,
        r.first_due,
        r.ends,
        r.counterparty_id,
        r.category_id,
        r.purpose_id,
        &r.past_amounts,
        &r.past_amounts_from,
    )
    .execute(&mut *db)
    .await?;
    let written = list(db, Some(&[r.id])).await?.pop();
    written.ok_or(sqlx::Error::RowNotFound)
}

pub async fn delete(db: impl PgExecutor<'_>, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM recurring WHERE id = $1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// A transaction's splits that pay one of them, added up.
#[derive(Debug, Clone)]
pub struct PaymentRow {
    pub recurring_id: Uuid,
    pub transaction_id: Uuid,
    pub date: Date,
    pub description: String,
    pub amount: Decimal,
    /// Yours: where it was paid from, or into.
    pub account_id: Uuid,
}

/// Every payment, by date; or only of `ids`.
pub async fn payments(
    db: impl PgExecutor<'_>,
    ids: Option<&[Uuid]>,
) -> Result<Vec<PaymentRow>, sqlx::Error> {
    sqlx::query_as!(
        PaymentRow,
        r#"SELECT r.id AS recurring_id, t.id AS transaction_id, t.date, t.description,
                  sum(CASE WHEN r.kind = 'expense' THEN s.from_quantity
                           ELSE s.to_quantity END) AS "amount!",
                  (array_agg(CASE WHEN r.kind = 'expense' THEN s.from_account_id
                                  ELSE s.to_account_id END ORDER BY s.position))[1]
                      AS "account_id!"
           FROM recurring r
           JOIN split s ON s.recurring_id = r.id
           JOIN transaction t ON t.id = s.transaction_id
           WHERE $1::uuid[] IS NULL OR r.id = ANY($1)
           GROUP BY r.id, t.id
           ORDER BY t.date, t.id"#,
        ids
    )
    .fetch_all(db)
    .await
}

/// The latest day each account has a transaction or a balance check.
pub async fn known_to(db: impl PgExecutor<'_>) -> Result<Vec<(Uuid, Date)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT account_id AS "account_id!", max(date) AS "date!"
           FROM (SELECT s.from_account_id AS account_id, t.date
                 FROM split s JOIN transaction t ON t.id = s.transaction_id
                 UNION ALL
                 SELECT s.to_account_id, t.date
                 FROM split s JOIN transaction t ON t.id = s.transaction_id
                 UNION ALL
                 SELECT account_id, date FROM balance_check) d
           WHERE account_id IS NOT NULL
           GROUP BY account_id"#
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.account_id, r.date)).collect())
}

/// An income or expense that pays nothing recurring yet.
#[derive(Debug, Clone)]
pub struct LooseRow {
    pub transaction_id: Uuid,
    pub position: i16,
    pub date: Date,
    pub description: String,
    /// Yours.
    pub account_id: Uuid,
    /// Positive.
    pub amount: Decimal,
    pub commodity_id: Uuid,
    /// `expense` or `income`.
    pub kind: String,
    pub counterparty_id: Option<Uuid>,
    /// The other side, when it's one of your accounts.
    pub other_account_id: Option<Uuid>,
    pub category_id: Option<Uuid>,
    pub purpose_id: Option<Uuid>,
}

/// Every split that is an income or expense and pays nothing recurring, by
/// date.
pub async fn loose(db: impl PgExecutor<'_>) -> Result<Vec<LooseRow>, sqlx::Error> {
    sqlx::query_as!(
        LooseRow,
        r#"SELECT x.transaction_id AS "transaction_id!", x.position AS "position!",
                  x.date AS "date!", x.text AS "description!",
                  CASE x.kind WHEN 'expense' THEN x.from_account_id
                              ELSE x.to_account_id END AS "account_id!",
                  CASE x.kind WHEN 'expense' THEN x.from_quantity
                              ELSE x.to_quantity END AS "amount!",
                  CASE x.kind WHEN 'expense' THEN x.from_commodity_id
                              ELSE x.to_commodity_id END AS "commodity_id!",
                  x.kind AS "kind!",
                  coalesce(x.from_counterparty_id, x.to_counterparty_id) AS counterparty_id,
                  CASE x.kind WHEN 'expense' THEN x.to_account_id
                              ELSE x.from_account_id END AS other_account_id,
                  x.category_id, x.purpose_id
           FROM (SELECT s.*, t.date, coalesce(s.description, t.description) AS text,
                        CASE WHEN s.to_account_id IS NULL THEN 'expense'
                             WHEN s.from_account_id IS NULL THEN 'income'
                             WHEN f.liquid AND NOT g.liquid THEN 'expense'
                             WHEN g.liquid AND NOT f.liquid THEN 'income' END AS kind
                 FROM split s
                 JOIN transaction t ON t.id = s.transaction_id
                 LEFT JOIN account f ON f.id = s.from_account_id
                 LEFT JOIN account g ON g.id = s.to_account_id
                 LEFT JOIN counterparty c
                        ON c.id = coalesce(s.from_counterparty_id, s.to_counterparty_id)
                 WHERE s.recurring_id IS NULL AND (c.system IS NULL OR c.system = 'cash')) x
           WHERE x.kind IS NOT NULL
           ORDER BY x.date, x.transaction_id, x.position"#
    )
    .fetch_all(db)
    .await
}
