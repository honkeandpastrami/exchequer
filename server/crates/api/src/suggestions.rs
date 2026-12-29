//! Running the suggestion stack on staged files.
//! The levels are suggesters ([`suggest::Suggester`]), in order: the
//! configured local method, trained on the ledger as it is and kept until
//! the ledger changes, then remote AI if configured, shown the local
//! method's evidence.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use sqlx::{PgConnection, PgPool};
use store::imports::{AccountSuggestion, RowRow, StatementRow, SuggestionRow, UnshownRow};
use suggest::{
    Candidate, Due, Facts, History, Label, Method, Row, Statement, StatementKind, Suggester, Value,
    stack,
};
use suggest_remote_ai::QUESTIONS;
use uuid::Uuid;

use crate::problem::Problem;

/// A trained suggester, and what it was trained on (the method's ID and
/// the history's snapshot).
type Trained = Option<(String, Arc<dyn Suggester>)>;

/// The suggestion stack's configuration, and the trained local method.
#[derive(Clone)]
pub struct Suggestions {
    local: Option<&'static dyn Method>,
    /// The local method trained on a snapshot of the history.
    trained: Arc<Mutex<Trained>>,
    /// Held while the local method learns: once at a time.
    learning: Arc<tokio::sync::Mutex<()>>,
    /// The evaluation that runs.
    running: crate::evaluations::Running,
    remote: Option<Arc<suggest_remote_ai::Remote>>,
}

impl Default for Suggestions {
    /// The default local method.
    fn default() -> Self {
        Self::new(suggest_local_ai::METHODS.first().copied())
    }
}

impl Suggestions {
    /// `local`: the local AI method, or none to suggest nothing locally.
    #[must_use]
    pub fn new(local: Option<&'static dyn Method>) -> Self {
        Self {
            local,
            trained: Arc::default(),
            learning: Arc::default(),
            running: Arc::default(),
            remote: None,
        }
    }

    /// With remote AI, asked after the local method.
    #[must_use]
    pub fn with_remote(self, remote: Option<Arc<suggest_remote_ai::Remote>>) -> Self {
        Self { remote, ..self }
    }

    pub(crate) fn local(&self) -> Option<&'static dyn Method> {
        self.local
    }

    pub(crate) fn remote(&self) -> Option<&Arc<suggest_remote_ai::Remote>> {
        self.remote.as_ref()
    }

    pub(crate) fn running(&self) -> &crate::evaluations::Running {
        &self.running
    }

    /// The local method, trained on the ledger as it is now.
    pub(crate) async fn trained(
        &self,
        db: &mut PgConnection,
    ) -> Result<Option<Arc<dyn Suggester>>, Problem> {
        if self.local.is_none() {
            return Ok(None);
        }
        let history = Arc::new(history(db).await?);
        self.train(db, &history).await
    }

    async fn train(
        &self,
        db: &mut PgConnection,
        history: &Arc<History>,
    ) -> Result<Option<Arc<dyn Suggester>>, Problem> {
        let Some(method) = self.local else {
            return Ok(None);
        };
        let from = store::learned::snapshot(&mut *db, &method.id()).await?;
        let key = format!(
            "{}/{}/{}",
            method.id(),
            history.snapshot(),
            from.unwrap_or_default()
        );
        if let Ok(t) = self.trained.lock()
            && let Some((k, m)) = t.as_ref()
            && *k == key
        {
            return Ok(Some(m.clone()));
        }
        let learned = store::learned::model(db, &method.id()).await?;
        let trained = self.trained.clone();
        let history = history.clone();
        tokio::task::spawn_blocking(move || {
            let m: Arc<dyn Suggester> = Arc::from(method.train(&history, learned.as_ref()));
            if let Ok(mut t) = trained.lock() {
                *t = Some((key, m.clone()));
            }
            m
        })
        .await
        .map(Some)
        .map_err(|_| Problem::internal())
    }

    /// When the server starts: what was running isn't, and local AI learns.
    pub async fn start(&self, pool: PgPool) {
        if let Err(e) = store::evaluations::interrupted(&pool).await {
            tracing::error!(error = %e, "evaluations of AI couldn't be updated");
        }
        self.learn(pool);
    }

    /// Has the local method learn from the ledger as it is now, in the
    /// background; what it learned before is used until then.
    pub(crate) fn learn(&self, pool: PgPool) {
        let this = self.clone();
        tokio::spawn(async move {
            let _one = this.learning.lock().await;
            if let Err(e) = this.learned(&pool).await {
                tracing::error!(error = e.title, "local AI couldn't learn from the ledger");
            }
        });
    }

    async fn learned(&self, pool: &PgPool) -> Result<(), Problem> {
        let Some(method) = self.local else {
            return Ok(());
        };
        let history = {
            let mut db = pool.acquire().await?;
            let history = history(&mut db).await?;
            let from = store::learned::snapshot(&mut *db, &method.id()).await?;
            if from.is_some_and(|s| s == history.snapshot()) {
                return Ok(());
            }
            history
        };
        let started = std::time::Instant::now();
        let (snapshot, model) =
            tokio::task::spawn_blocking(move || (history.snapshot(), method.learn(&history)))
                .await
                .map_err(|_| Problem::internal())?;
        if let Some(model) = model {
            store::learned::save(pool, &method.id(), &snapshot, &model).await?;
            tracing::info!(method = method.id(), took = ?started.elapsed(), "local AI learned");
        }
        Ok(())
    }

    /// The levels, in order, trained on the ledger as it is now.
    pub(crate) async fn levels(
        &self,
        db: &mut PgConnection,
    ) -> Result<Vec<Arc<dyn Suggester>>, Problem> {
        let mut levels: Vec<Arc<dyn Suggester>> = Vec::new();
        if self.local.is_none() && self.remote.is_none() {
            return Ok(levels);
        }
        let history = Arc::new(history(db).await?);
        let local = self.train(db, &history).await?;
        levels.extend(local.clone());
        if let Some(r) = self.remote.clone() {
            let catalog = catalog(db).await?;
            let level = tokio::task::spawn_blocking(move || {
                r.level(&history, &catalog, local, QUESTIONS[0])
            })
            .await
            .map_err(|_| Problem::internal())?;
            levels.push(Arc::new(level));
        }
        Ok(levels)
    }
}

/// Your accounts, as suggesters see them.
pub(crate) async fn accounts(db: &mut PgConnection) -> Result<Vec<suggest::Account>, Problem> {
    Ok(store::history::accounts(&mut *db)
        .await?
        .into_iter()
        .map(|a| suggest::Account {
            id: a.id,
            kind: a.kind,
            owner: a.owner_id,
            liquid: a.liquid,
            archived: a.archived,
        })
        .collect())
}

/// The ledger's labeled history (store::history).
pub(crate) async fn history(db: &mut PgConnection) -> Result<History, Problem> {
    let accounts = accounts(db).await?;
    let mut bank: HashMap<(Uuid, Uuid), serde_json::Value> = store::history::bank_rows(&mut *db)
        .await?
        .into_iter()
        .map(|r| ((r.transaction_id, r.account_id), r.raw))
        .collect();
    let examples: Vec<suggest::Example> = store::history::examples(&mut *db)
        .await?
        .into_iter()
        .map(|e| {
            let raw = bank
                .remove(&(e.transaction_id, e.account_id))
                .unwrap_or_default();
            suggest::Example {
                transaction: e.transaction_id,
                account: e.account_id,
                date: e.date,
                amount: e.amount,
                bank: raw.as_object().and_then(bank_import::description),
                raw,
                description: e.description,
                labels: suggest::Labels {
                    counterparty: e
                        .transfer_account_id
                        .map_or_else(|| e.counterparty_id.into(), Value::Account),
                    category: e.category_id.into(),
                    purpose: e.purpose_id.into(),
                    recurring: e.recurring_id.into(),
                },
            }
        })
        .collect();
    let answers = store::history::answers(&mut *db)
        .await?
        .into_iter()
        // In parts, none is the whole's.
        .filter(|a| a.parts.is_none())
        .filter_map(|a| {
            Some(suggest::Answer {
                transaction: a.transaction_id,
                label: Label::ALL.into_iter().find(|l| l.as_str() == a.label)?,
                suggested: a.suggested,
            })
        });
    let ids: Vec<Uuid> = accounts.iter().map(|a| a.id).collect();
    Ok(History {
        corrections: suggest::corrections(&ids, &examples, answers),
        accounts,
        examples,
        recurring: crate::recurring::due_dates(db).await?,
        names: store::history::counterparties(&mut *db).await?,
    })
}

/// What remote AI may name: account numbers as their last four only.
pub(crate) async fn catalog(db: &mut PgConnection) -> Result<suggest_remote_ai::Catalog, Problem> {
    let c = store::history::catalog(db).await?;
    Ok(suggest_remote_ai::Catalog {
        accounts: c
            .accounts
            .into_iter()
            .map(|a| suggest_remote_ai::AccountInfo {
                id: a.id,
                name: a.name,
                kind: a.kind,
                owner: a.owner_id,
                numbers: a.numbers.iter().map(|n| n.last4().to_owned()).collect(),
                archived: a.archived,
            })
            .collect(),
        counterparties: c.counterparties,
        cash: c.cash,
        categories: c.categories,
        parties: c
            .parties
            .into_iter()
            .map(|(id, name, kind)| suggest_remote_ai::PartyInfo { id, name, kind })
            .collect(),
        recurring: c.recurring,
    })
}

/// The suggester's ID, recorded the first time it's seen.
async fn suggester_id(db: &mut PgConnection, s: &dyn Suggester) -> Result<Uuid, Problem> {
    let i = s.identity();
    Ok(store::imports::suggester(db, i.kind.as_str(), &i.name, &i.version, &i.details).await?)
}

/// The facts a row brings: the labels you chose.
fn facts(r: &RowRow) -> Facts {
    let chosen: Vec<Label> = Label::ALL
        .into_iter()
        .filter(|l| r.chosen.iter().any(|c| c == l.as_str()))
        .collect();
    stack::facts(
        &chosen,
        &suggest::Labels {
            counterparty: r
                .transfer_account_id
                .map_or_else(|| r.counterparty_id.into(), Value::Account),
            category: r.category_id.into(),
            purpose: r.purpose_id.into(),
            recurring: r.recurring_id.into(),
        },
    )
}

fn row(
    r: &RowRow,
    account: Option<Uuid>,
    transfer_candidates: Vec<Candidate>,
    due: Vec<Due>,
) -> Row {
    Row {
        account,
        date: r.date,
        amount: r.amount,
        description: r.description.clone(),
        bank: r.raw.as_object().and_then(bank_import::description),
        raw: r.raw.clone(),
        facts: facts(r),
        transfer_candidates,
        due,
        duplicates: r.match_transaction_id,
    }
}

/// Each row's potential transfer matches: rows of every staged
/// import, in your other accounts, in the same commodity, with the opposite
/// amount, dated within a few days, that will become new transactions.
pub(crate) async fn candidates(
    db: &mut PgConnection,
    import_id: Uuid,
    statement: i16,
) -> Result<std::collections::HashMap<i32, Vec<Candidate>>, Problem> {
    let all = store::imports::matchable(&mut *db).await?;
    let Some(mine) = all
        .iter()
        .find(|r| r.import_id == import_id && r.statement == statement)
    else {
        return Ok(std::collections::HashMap::new());
    };
    let (Some(account), commodity) = (mine.account_id, mine.commodity_id) else {
        return Ok(std::collections::HashMap::new());
    };
    let others: Vec<(Uuid, time::Date, rust_decimal::Decimal)> = all
        .iter()
        .filter(|r| {
            r.commodity_id == commodity
                && matches!(r.status.as_str(), "new" | "transfer_pair")
                && r.decision.as_deref() != Some("omit")
        })
        .filter_map(|r| Some((r.account_id?, r.date, r.amount)))
        .collect();
    Ok(all
        .iter()
        .filter(|r| r.import_id == import_id && r.statement == statement)
        .map(|r| {
            (
                r.position,
                suggest::candidates(account, r.date, r.amount, others.iter().copied()),
            )
        })
        .collect())
}

fn per_mille(c: u16) -> i16 {
    i16::try_from(c.min(1000)).unwrap_or(1000)
}

/// Suggests the account of a statement that has none of its own, replacing
/// what was suggested before.
pub(crate) async fn account(
    db: &mut PgConnection,
    levels: &[Arc<dyn Suggester>],
    import_id: Uuid,
    file_name: Option<&str>,
    s: &StatementRow,
) -> Result<(), Problem> {
    if s.account_id.is_some() {
        return Ok(());
    }
    let rows =
        store::imports::rows(&mut *db, import_id, Some(s.position), None, None, i64::MAX).await?;
    let statement = Statement {
        file_name: file_name.map(str::to_owned),
        number: s.account_number.as_ref().map(|n| n.last4().to_owned()),
        kind: s.kind.as_deref().map(|k| {
            if k == "credit_card" {
                StatementKind::CreditCard
            } else {
                StatementKind::Bank
            }
        }),
        rows: rows
            .iter()
            .map(|r| row(r, None, Vec::new(), Vec::new()))
            .collect(),
    };
    let owned = levels.to_vec();
    let pick = tokio::task::spawn_blocking(move || {
        let refs: Vec<&dyn Suggester> = owned.iter().map(AsRef::as_ref).collect();
        stack::account(&refs, &statement)
    })
    .await
    .map_err(|_| Problem::internal())?;
    let suggestion = match pick {
        Some(p) => Some(AccountSuggestion {
            account_id: p.guess.value,
            suggester_id: suggester_id(db, levels[p.level].as_ref()).await?,
            confidence: per_mille(p.guess.confidence),
            reason: p.guess.reason,
        }),
        None => None,
    };
    store::imports::set_account_suggestion(&mut *db, import_id, s.position, suggestion.as_ref())
        .await?;
    Ok(())
}

/// Suggests the labels of a statement's rows, replacing what was suggested
/// before; labels you chose are facts, never suggested, and what was
/// suggested for them stays, to be recorded with your choice. With `keep`, a
/// confident suggestion stays too, and counts as a fact for the rest. True
/// if a suggestion changed.
pub(crate) async fn labels(
    db: &mut PgConnection,
    levels: &[Arc<dyn Suggester>],
    import_id: Uuid,
    statement: i16,
    keep: bool,
) -> Result<bool, Problem> {
    let (_, s) = store::imports::statements(&mut *db, &[import_id])
        .await?
        .into_iter()
        .find(|(_, s)| s.position == statement)
        .ok_or_else(Problem::internal)?;
    let account = s.effective_account();
    let staged =
        store::imports::rows(&mut *db, import_id, Some(statement), None, None, i64::MAX).await?;
    let keys: Vec<(i16, i32)> = staged.iter().map(|r| (statement, r.position)).collect();
    let before = store::imports::suggestions(&mut *db, import_id, &keys).await?;
    let chosen: HashSet<(i32, &str)> = staged
        .iter()
        .flat_map(|r| r.chosen.iter().map(|c| (r.position, c.as_str())))
        .collect();
    let mut kept: Vec<&SuggestionRow> = before
        .iter()
        .filter(|s| {
            chosen.contains(&(s.position, s.label.as_str()))
                || (keep && s.confidence >= store::imports::CONFIDENT)
        })
        .collect();
    let recurring = crate::recurring::due_dates(db).await?;
    let mut candidates = candidates(db, import_id, statement).await?;
    let rows: Vec<Row> = staged
        .iter()
        .map(|r| {
            let c = candidates.remove(&r.position).unwrap_or_default();
            let due = suggest::due(
                &recurring,
                Some(s.commodity_id),
                r.date,
                r.amount,
                r.match_transaction_id,
            );
            // Not what was paid or changed since.
            kept.retain(|k| {
                k.position != r.position
                    || k.label != Label::Recurring.as_str()
                    || chosen.contains(&(k.position, k.label.as_str()))
                    || due.iter().any(|d| Some(d.recurring) == k.value)
            });
            let mut row = row(r, account, c, due);
            for k in kept.iter().filter(|k| k.position == r.position) {
                if let Some(l) = Label::ALL.into_iter().find(|l| l.as_str() == k.label)
                    && row.facts.get(l).is_none()
                {
                    row.facts.set(l, kept_value(k, l));
                }
            }
            row
        })
        .collect();
    let accounts = accounts(db).await?;
    let owned = levels.to_vec();
    let picks = tokio::task::spawn_blocking(move || {
        let refs: Vec<&dyn Suggester> = owned.iter().map(AsRef::as_ref).collect();
        stack::labels(&refs, &rows, &accounts)
    })
    .await
    .map_err(|_| Problem::internal())?;
    let mut unshown: Vec<UnshownRow> = store::imports::unshown(&mut *db, import_id)
        .await?
        .into_iter()
        .filter(|u| {
            u.statement == statement
                && (chosen.contains(&(u.position, u.label.as_str()))
                    || kept
                        .iter()
                        .any(|k| k.position == u.position && k.label == u.label))
        })
        .collect();
    let mut ids: Vec<Option<Uuid>> = vec![None; levels.len()];
    let mut items: Vec<SuggestionRow> = kept.into_iter().cloned().collect();
    for (r, mut p) in staged.iter().zip(picks) {
        let others = std::mem::take(&mut p.others);
        let picked = Label::ALL
            .into_iter()
            .filter_map(|l| p.get(l).map(|pick| (l, pick.clone(), true)));
        for (l, pick, best) in picked.chain(others.into_iter().map(|(l, o)| (l, o, false))) {
            let id = match ids[pick.level] {
                Some(id) => id,
                None => {
                    let id = suggester_id(db, levels[pick.level].as_ref()).await?;
                    ids[pick.level] = Some(id);
                    id
                }
            };
            let value = pick.guess.value;
            let confidence = per_mille(pick.guess.confidence);
            // A purpose names someone and a category something; "none" is
            // neither. Most rows pay nothing recurring: it goes unsaid.
            if best && (l == Label::Counterparty || value.id().is_some()) {
                items.push(SuggestionRow {
                    statement,
                    position: r.position,
                    label: l.as_str().to_owned(),
                    value: value.id(),
                    account_id: value.account(),
                    suggester_id: id,
                    confidence,
                    reason: pick.guess.reason.chars().take(500).collect(),
                });
            } else {
                unshown.push(UnshownRow {
                    statement,
                    position: r.position,
                    label: l.as_str().to_owned(),
                    suggester_id: id,
                    value: value.id().or(value.account()),
                    confidence,
                });
            }
        }
    }
    store::imports::set_unshown(db, import_id, statement, &unshown).await?;
    let sorted = |v: &[SuggestionRow]| {
        let mut v = v.to_vec();
        v.sort_by(|a, b| (a.position, &a.label).cmp(&(b.position, &b.label)));
        v
    };
    let changed = sorted(&before) != sorted(&items);
    if changed {
        store::imports::set_suggestions(db, import_id, statement, &items).await?;
    }
    Ok(changed)
}

/// A stored suggestion's value, as a fact.
fn kept_value(s: &SuggestionRow, label: Label) -> Value {
    match (label, s.account_id) {
        (Label::Counterparty, Some(a)) => Value::Account(a),
        _ => s.value.into(),
    }
}
