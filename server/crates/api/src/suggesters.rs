//! `/api/v1/suggesters/labeled`: what local AI learns from, and what AI
//! answered.

use std::collections::HashMap;

use axum::extract::State;
use rust_decimal::Decimal;
use serde::Serialize;
use time::Date;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::problem::Problem;
use crate::suggestions::{catalog, history};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(labeled))
}

/// What local AI learns from, and how its and remote AI's answers turned out:
/// to try other methods on, away from the server.
#[derive(Debug, Serialize, ToSchema)]
pub struct Labeled {
    accounts: Vec<LabeledAccount>,
    counterparties: Vec<Named>,
    /// The built-in Cash, a counterparty.
    cash: Option<Uuid>,
    categories: Vec<Named>,
    parties: Vec<LabeledParty>,
    recurring: Vec<LabeledRecurring>,
    /// By date. A transfer is there twice, once from each account.
    examples: Vec<LabeledExample>,
    /// Oldest first.
    answers: Vec<LabeledAnswer>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Named {
    id: Uuid,
    name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledAccount {
    id: Uuid,
    name: String,
    kind: String,
    owner: Uuid,
    liquid: bool,
    archived: bool,
    /// The last four of each number it's known by.
    numbers: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledParty {
    id: Uuid,
    name: String,
    kind: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledRecurring {
    id: Uuid,
    name: String,
    income: bool,
    commodity: Uuid,
    dues: Vec<LabeledDue>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledDue {
    #[schema(value_type = String)]
    date: Date,
    #[schema(value_type = String)]
    expected: Decimal,
    /// The transaction that paid it.
    paid_by: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledExample {
    transaction: Uuid,
    account: Uuid,
    #[schema(value_type = String)]
    date: Date,
    /// Signed: positive into the account.
    #[schema(value_type = String)]
    amount: Decimal,
    description: String,
    /// The bank's own text, if it came with a bank row.
    bank_description: Option<String>,
    /// The bank's fields that say what kind of transaction it is.
    #[schema(value_type = Object)]
    bank_fields: serde_json::Value,
    counterparty: Option<Uuid>,
    /// For a transfer: the other account.
    transfer_account: Option<Uuid>,
    category: Option<Uuid>,
    purpose: Option<Uuid>,
    recurring: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LabeledAnswer {
    transaction: Uuid,
    label: String,
    /// The suggester's level, name and version.
    level: String,
    name: String,
    version: String,
    suggested: Option<Uuid>,
    /// Per mille.
    confidence: i16,
    committed: Option<Uuid>,
    /// For a row added in parts: what each was given.
    parts: Option<Vec<Option<Uuid>>>,
    /// Whether it was the suggestion shown.
    shown: bool,
    /// `person` or `agent`, if one set what was committed.
    chosen_by: Option<String>,
}

/// The labeled transactions local AI learns from, and every answer AI gave for
/// a committed row, with what was committed. Your accounts' numbers are their
/// last four only; the bank's texts are as the bank wrote them.
#[utoipa::path(get, path = "/suggesters/labeled", tag = "suggesters", security(("bearer" = [])),
    responses((status = OK, body = Labeled)))]
async fn labeled(State(state): State<AppState>) -> Result<axum::Json<Labeled>, Problem> {
    // One moment's data: a commit meanwhile is wholly in it or not.
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let history = history(&mut tx).await?;
    let catalog = catalog(&mut tx).await?;
    let answers = store::history::answers(&mut *tx).await?;
    drop(tx);
    let named = |v: Vec<(Uuid, String)>| -> Vec<Named> {
        v.into_iter().map(|(id, name)| Named { id, name }).collect()
    };
    let names: HashMap<Uuid, String> = catalog.recurring.into_iter().collect();
    let liquid: HashMap<Uuid, bool> = history.accounts.iter().map(|a| (a.id, a.liquid)).collect();
    Ok(axum::Json(Labeled {
        accounts: catalog
            .accounts
            .into_iter()
            .map(|a| LabeledAccount {
                liquid: liquid.get(&a.id).copied().unwrap_or(true),
                id: a.id,
                name: a.name,
                kind: a.kind,
                owner: a.owner,
                archived: a.archived,
                numbers: a.numbers,
            })
            .collect(),
        counterparties: named(catalog.counterparties),
        cash: catalog.cash,
        categories: named(catalog.categories),
        parties: catalog
            .parties
            .into_iter()
            .map(|p| LabeledParty {
                id: p.id,
                name: p.name,
                kind: p.kind,
            })
            .collect(),
        recurring: history
            .recurring
            .into_iter()
            .map(|r| LabeledRecurring {
                name: names.get(&r.id).cloned().unwrap_or_default(),
                id: r.id,
                income: r.income,
                commodity: r.commodity,
                dues: r
                    .dues
                    .into_iter()
                    .map(|d| LabeledDue {
                        date: d.date,
                        expected: d.expected,
                        paid_by: d.paid_by,
                    })
                    .collect(),
            })
            .collect(),
        examples: history
            .examples
            .into_iter()
            .map(|e| LabeledExample {
                transaction: e.transaction,
                account: e.account,
                date: e.date,
                amount: e.amount,
                description: e.description,
                bank_description: e.bank,
                bank_fields: suggest_remote_ai::bank_fields(&e.raw),
                counterparty: e.labels.counterparty.id(),
                transfer_account: e.labels.counterparty.account(),
                category: e.labels.category.id(),
                purpose: e.labels.purpose.id(),
                recurring: e.labels.recurring.id(),
            })
            .collect(),
        answers: answers
            .into_iter()
            .map(|a| LabeledAnswer {
                transaction: a.transaction_id,
                label: a.label,
                level: a.kind,
                name: a.name,
                version: a.version,
                suggested: a.suggested,
                confidence: a.confidence,
                committed: a.committed,
                parts: a.parts,
                shown: a.shown,
                chosen_by: a.chosen_by,
            })
            .collect(),
    }))
}
