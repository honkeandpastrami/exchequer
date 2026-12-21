//! What undo (`crate::undo`) needs of transactions: putting back the
//! version an edit replaced, and checking one whose delete was undone.

use ledger::Month;
use serde::Deserialize;
use sqlx::PgConnection;
use store::audit::Action;
use time::Date;
use uuid::Uuid;

use super::{
    By, ExternalRef, Leg, NewSplit, NewTransaction, adjusts, by_hand, check_open, classify,
    duplicate_ref, from_one, new_split_from_row, normalize, output, to_full,
};
use crate::auth::Principal;
use crate::common::{audit, write_error};
use crate::problem::Problem;

/// A transaction as the audit log kept it (its API form). Versions recorded
/// before a field existed lack it.
#[derive(Debug, Deserialize)]
struct Version {
    date: Date,
    description: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    external_refs: Vec<ExternalRef>,
    splits: Vec<VersionSplit>,
}

#[derive(Debug, Deserialize)]
struct VersionSplit {
    from: Leg,
    to: Leg,
    #[serde(default)]
    purpose_id: Option<Uuid>,
    #[serde(default)]
    category_id: Option<Uuid>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    settles: Option<Month>,
}

impl Version {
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

/// The transaction as the API shows it now, locked; `None` if it's gone.
pub(crate) async fn current(
    db: &mut PgConnection,
    id: Uuid,
) -> Result<Option<serde_json::Value>, Problem> {
    let Some(full) = store::transactions::get(&mut *db, id, true).await? else {
        return Ok(None);
    };
    let t = from_one(&mut *db, full).await?;
    serde_json::to_value(&t)
        .map(Some)
        .map_err(|_| Problem::internal())
}

/// Replaces the transaction with `version` (an audit log copy), with every
/// check an edit makes, and records it.
pub(crate) async fn put_back(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    version: &serde_json::Value,
) -> Result<(), Problem> {
    let version: Version = serde_json::from_value(version.clone())
        .map_err(|_| Problem::invalid("an earlier version of a transaction can't be read"))?;
    let req = normalize(version.request())?;
    let current = store::transactions::get(&mut *db, id, true)
        .await?
        .ok_or_else(Problem::not_found)?;
    let batch = current.transaction.import_batch_id;
    check_open(&mut *db, &[current.transaction.date, req.date]).await?;
    let before = from_one(&mut *db, current).await?;
    let classified = classify(&mut *db, &req.splits).await?;
    let changes = before.adjusts() || adjusts(classified.iter().map(|c| c.kind));
    by_hand(&mut *db, By::Hand, batch, changes).await?;
    let version = store::transactions::upsert(&mut *db, &to_full(id, batch, &req))
        .await
        .map_err(|e| write_error(e, duplicate_ref))?;
    let after = output(id, version, batch, req, classified);
    audit(
        db,
        principal,
        Action::Update,
        "transaction",
        id,
        Some(&before),
        Some(&after),
    )
    .await
}

/// Checks a transaction whose rows were just put back as an edit would (its
/// month open, its splits still within the ledger's rules, since what they
/// refer to may have changed), and records it as created.
pub(crate) async fn restored(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
) -> Result<(), Problem> {
    let full = store::transactions::get(&mut *db, id, false)
        .await?
        .ok_or_else(Problem::internal)?;
    check_open(&mut *db, &[full.transaction.date]).await?;
    let splits: Vec<NewSplit> = full.splits.iter().map(new_split_from_row).collect();
    let classified = classify(&mut *db, &splits).await?;
    let batch = full.transaction.import_batch_id;
    by_hand(
        &mut *db,
        By::Hand,
        batch,
        adjusts(classified.iter().map(|c| c.kind)),
    )
    .await?;
    let t = from_one(&mut *db, full).await?;
    audit(
        db,
        principal,
        Action::Create,
        "transaction",
        id,
        None,
        Some(&t),
    )
    .await
}
