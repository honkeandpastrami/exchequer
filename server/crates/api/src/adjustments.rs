//! Opening balances and reconciliations as the API shows them: one account
//! and a signed amount (design §3.2). They're stored as splits against a
//! built-in counterparty; this is the one place that turns those into what
//! a client reads, so none ever sees that counterparty.

use ledger::Amount;
use serde::Serialize;
use serde_json::{Map, Value};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::problem::Problem;
use crate::transactions::Leg;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AdjustmentType {
    OpeningBalance,
    Reconciliation,
}

impl AdjustmentType {
    const fn name(self) -> &'static str {
        match self {
            Self::OpeningBalance => "opening_balance",
            Self::Reconciliation => "reconciliation",
        }
    }
}

/// A balance set or corrected: an operation on one account, not money moved
/// between two parties.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Adjustment {
    #[serde(rename = "type")]
    kind: AdjustmentType,
    account_id: Uuid,
    commodity_id: Uuid,
    /// Positive adds to the account, negative takes from it.
    #[schema(value_type = String, example = "-20.00")]
    amount: Amount,
}

/// The built-in counterparties adjustments are stored against.
pub(crate) struct Stored {
    opening_balances: Uuid,
    reconciliation: Uuid,
}

impl Stored {
    pub(crate) async fn load(db: &mut PgConnection) -> Result<Self, Problem> {
        Ok(Self {
            opening_balances: store::counterparties::opening_balances(&mut *db)
                .await?
                .ok_or_else(Problem::internal)?,
            reconciliation: store::counterparties::reconciliation(&mut *db)
                .await?
                .ok_or_else(Problem::internal)?,
        })
    }

    fn kind(&self, counterparty: Uuid) -> Option<AdjustmentType> {
        if counterparty == self.opening_balances {
            Some(AdjustmentType::OpeningBalance)
        } else if counterparty == self.reconciliation {
            Some(AdjustmentType::Reconciliation)
        } else {
            None
        }
    }

    /// The adjustment a split is, if it's one.
    pub(crate) fn adjustment(&self, from: &Leg, to: &Leg) -> Option<Adjustment> {
        let of = |theirs: &Leg, ours: &Leg, amount: Amount| {
            Some(Adjustment {
                kind: self.kind(theirs.counterparty_id?)?,
                account_id: ours.account_id?,
                commodity_id: ours.commodity_id,
                amount,
            })
        };
        of(from, to, to.quantity).or_else(|| of(to, from, -from.quantity))
    }

    /// Brings a transaction the audit log kept to the form the API has now:
    /// older ones have their adjustment among the splits.
    pub(crate) fn update_snapshot(&self, transaction: &mut Value) {
        let Some(splits) = transaction.get_mut("splits").and_then(Value::as_array_mut) else {
            return;
        };
        let leg = |s: &Value, side: &str| serde_json::from_value::<Leg>(s[side].clone()).ok();
        let mut found = None;
        splits.retain(|s| {
            let adjustment = leg(s, "from")
                .zip(leg(s, "to"))
                .and_then(|(from, to)| self.adjustment(&from, &to));
            let ordinary = adjustment.is_none();
            found = found.take().or(adjustment);
            ordinary
        });
        if let Some(a) = found {
            transaction["adjustment"] = serde_json::json!(a);
        }
    }

    /// The same for a row of the `split` table, whole or only the columns
    /// that changed.
    pub(crate) fn update_row(&self, row: &mut Map<String, Value>) {
        let kind = |row: &Map<String, Value>, side: &str| {
            let id = row.get(&format!("{side}_counterparty_id"))?.as_str()?;
            self.kind(Uuid::try_parse(id).ok()?)
        };
        let (kind, ours, sign) = if let Some(k) = kind(row, "from") {
            (k, "to", "")
        } else if let Some(k) = kind(row, "to") {
            (k, "from", "-")
        } else {
            return;
        };
        let mut held = [None, None, None];
        for side in ["from", "to"] {
            row.remove(&format!("{side}_counterparty_id"));
            let columns = ["account_id", "commodity_id", "quantity"]
                .map(|c| row.remove(&format!("{side}_{c}")).filter(|v| !v.is_null()));
            if side == ours {
                held = columns;
            }
        }
        let [account, commodity, quantity] = held;
        row.insert("adjustment".to_owned(), kind.name().into());
        let amount = quantity
            .as_ref()
            .and_then(Value::as_str)
            .map(|q| format!("{sign}{q}").into());
        for (name, value) in [
            ("account_id", account),
            ("commodity_id", commodity),
            ("amount", amount),
        ] {
            if let Some(v) = value {
                row.insert(name.to_owned(), v);
            }
        }
    }
}
