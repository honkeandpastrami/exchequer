//! An account's opening balances (design §3.1): what it held when tracking
//! it started, one per commodity, set with the account. In the ledger each
//! is an adjustment with *Opening balances*, which only this module writes.
//!
//! Correcting one takes effect on its own date, so later balances shift. The
//! bank's word wins: a change that would unsettle a resolved balance check is
//! refused, as is one in a closed month.

use ledger::Amount;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use store::opening_balances::OpeningRow;
use time::Date;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::Principal;
use crate::balance_checks::{self, owed_positive, scaled, shown};
use crate::problem::Problem;
use crate::transactions::{self, Leg, NewTransaction, check_open, to_full};

/// What the account held in one commodity when tracking it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OpeningBalance {
    pub(crate) commodity_id: Uuid,
    /// Not later than the account's first transaction, in any commodity.
    pub(crate) date: Date,
    /// As the bank shows it (owed amounts positive on cards and mortgages).
    /// Never zero.
    #[schema(value_type = String, example = "1234.56")]
    pub(crate) amount: Amount,
}

/// The API form of a stored one, on an account of this kind.
pub(crate) fn output(r: &OpeningRow, kind: &str) -> Result<OpeningBalance, Problem> {
    let scale = u32::try_from(r.precision).map_err(|_| Problem::internal())?;
    Ok(OpeningBalance {
        commodity_id: r.commodity_id,
        date: r.date,
        amount: scaled(
            shown(Amount::from_decimal(r.quantity), owed_positive(kind)),
            scale,
        ),
    })
}

/// A balance starting on a day, in the ledger's sign.
type Start = (Date, Amount);

/// Refuses to replace `old` starts with `new` ones in a closed month, or if
/// that would change the balance a resolved check was resolved with.
async fn check_change(
    db: &mut PgConnection,
    account: Uuid,
    commodity: Uuid,
    old: &[Start],
    new: &[Start],
) -> Result<(), Problem> {
    let dates: Vec<Date> = old.iter().chain(new).map(|(d, _)| *d).collect();
    check_open(&mut *db, &dates).await?;
    let on = |starts: &[Start], day: Date| {
        starts
            .iter()
            .filter(|(d, _)| *d <= day)
            .try_fold(Amount::default(), |sum, (_, q)| sum.checked_add(*q))
            .map_err(|_| Problem::internal())
    };
    for day in balance_checks::resolved_days(&mut *db, account, commodity).await? {
        if on(old, day)? != on(new, day)? {
            return Err(Problem::conflict(format!(
                "the balance check on {day} is resolved, and this would change the opening \
                 balance under it: reconcile a new check instead, or delete that one first"
            )));
        }
    }
    Ok(())
}

/// The adjustment that books an opening balance.
async fn adjustment(
    db: &mut PgConnection,
    account: Uuid,
    commodity: Uuid,
    (date, quantity): Start,
) -> Result<NewTransaction, Problem> {
    let opening = store::counterparties::opening_balances(&mut *db)
        .await?
        .ok_or_else(Problem::internal)?;
    Ok(NewTransaction::adjustment(
        date,
        "Opening balance",
        Leg::new(Some(account), None, commodity, quantity),
        opening,
    ))
}

/// What changing an account's opening balances does to one commodity's.
struct Change<'a> {
    commodity: Uuid,
    old: Option<&'a OpeningRow>,
    new: Option<Start>,
}

/// Checks `wanted` as an account of `kind`'s whole list, and returns what
/// differs from `held`. Changes nothing.
async fn changes<'a>(
    db: &mut PgConnection,
    account: Uuid,
    kind: &str,
    held: &'a [OpeningRow],
    wanted: &[OpeningBalance],
) -> Result<Vec<Change<'a>>, Problem> {
    let invalid = |why: String| Problem::invalid(format!("opening_balances: {why}"));
    let mut changes = Vec::new();
    for (i, w) in wanted.iter().enumerate() {
        if wanted[..i].iter().any(|o| o.commodity_id == w.commodity_id) {
            return Err(invalid("one per commodity".to_owned()));
        }
        let commodity = store::commodities::get(&mut *db, w.commodity_id, false)
            .await?
            .ok_or_else(|| invalid(format!("unknown commodity {}", w.commodity_id)))?;
        if w.amount.as_decimal().is_zero() {
            return Err(invalid(format!("{} is zero: leave it out", commodity.code)));
        }
        if i64::from(w.amount.significant_scale()) > i64::from(commodity.precision) {
            return Err(invalid(format!(
                "{} has more decimals than {} allows ({})",
                w.amount, commodity.code, commodity.precision
            )));
        }
        let old = held.iter().find(|h| h.commodity_id == w.commodity_id);
        let quantity = shown(w.amount, owed_positive(kind));
        if old.is_some_and(|o| o.date == w.date && o.quantity == quantity.as_decimal()) {
            continue;
        }
        // One kept from before this rule may already be later: its amount
        // can still be corrected.
        if old.is_none_or(|o| o.date != w.date)
            && let Some(first) =
                store::opening_balances::first_transaction(&mut *db, account).await?
            && w.date > first
        {
            return Err(invalid(format!(
                "{} can't open after the account's first transaction, on {first}",
                commodity.code
            )));
        }
        changes.push(Change {
            commodity: w.commodity_id,
            old,
            new: Some((w.date, quantity)),
        });
    }
    changes.extend(
        held.iter()
            .filter(|h| !wanted.iter().any(|w| w.commodity_id == h.commodity_id))
            .map(|h| Change {
                commodity: h.commodity_id,
                old: Some(h),
                new: None,
            }),
    );
    for c in &changes {
        let old: Vec<Start> = c
            .old
            .map(|o| (o.date, Amount::from_decimal(o.quantity)))
            .into_iter()
            .collect();
        let new: Vec<Start> = c.new.into_iter().collect();
        check_change(&mut *db, account, c.commodity, &old, &new).await?;
    }
    Ok(changes)
}

/// Refuses what [`set`] would refuse.
pub(crate) async fn check(
    db: &mut PgConnection,
    account: Uuid,
    kind: &str,
    wanted: &[OpeningBalance],
) -> Result<(), Problem> {
    let held = store::opening_balances::of(&mut *db, &[account]).await?;
    changes(db, account, kind, &held, wanted).await.map(|_| ())
}

/// Makes `wanted` the whole list of opening balances of an account of
/// `kind`. The caller records it, as a change to the account.
pub(crate) async fn set(
    db: &mut PgConnection,
    principal: Principal,
    account: Uuid,
    kind: &str,
    wanted: &[OpeningBalance],
) -> Result<(), Problem> {
    let held = store::opening_balances::of(&mut *db, &[account]).await?;
    for c in changes(&mut *db, account, kind, &held, wanted).await? {
        match (c.old, c.new) {
            (Some(old), Some(new)) => rewrite(&mut *db, old, new).await?,
            (Some(old), None) => {
                store::transactions::delete(&mut *db, old.transaction_id).await?;
            }
            (None, Some(new)) => {
                let req = adjustment(&mut *db, account, c.commodity, new).await?;
                let batch = transactions::batch_for(&mut *db, principal, None).await?;
                let id = Uuid::now_v7();
                store::transactions::upsert(&mut *db, &to_full(id, batch, &req)).await?;
                store::opening_balances::tie(&mut *db, account, c.commodity, id).await?;
            }
            (None, None) => {}
        }
    }
    Ok(())
}

/// Books a stored opening balance as `new`, keeping its adjustment's
/// description, notes and tags.
async fn rewrite(db: &mut PgConnection, old: &OpeningRow, new: Start) -> Result<(), Problem> {
    let mut full = store::transactions::get(&mut *db, old.transaction_id, true)
        .await?
        .ok_or_else(Problem::internal)?;
    let req = adjustment(&mut *db, old.account_id, old.commodity_id, new).await?;
    let booked = to_full(old.transaction_id, full.transaction.import_batch_id, &req);
    full.transaction.date = new.0;
    full.splits = booked.splits;
    store::transactions::upsert(&mut *db, &full).await?;
    Ok(())
}

/// Deletes every opening balance of an account that's being deleted.
pub(crate) async fn clear(db: &mut PgConnection, account: Uuid) -> Result<(), Problem> {
    let held = store::opening_balances::of(&mut *db, &[account]).await?;
    let dates: Vec<Date> = held.iter().map(|h| h.date).collect();
    check_open(&mut *db, &dates).await?;
    for h in held {
        store::transactions::delete(&mut *db, h.transaction_id).await?;
    }
    Ok(())
}
