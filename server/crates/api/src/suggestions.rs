//! Running the suggestion stack on staged files.
//! The levels are suggesters ([`suggest::Suggester`]), in order: the
//! configured local method, trained on the ledger as it is and kept until
//! the ledger changes, then remote AI if configured, shown the local
//! method's evidence.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use store::imports::{AccountSuggestion, RowRow, StatementRow, SuggestionRow, UnshownRow};
use suggest::{
    Candidate, Due, Facts, Guess, History, Label, Method, Proposal, Row, Statement, StatementKind,
    Suggester, Value,
    stack::{self, Picks},
};
use suggest_remote_ai::params::{IN_USE, SIMILAR};
use uuid::Uuid;

use crate::jobs::{self, JobPhase};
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
    /// Suggesting again on staged files.
    again: Arc<crate::staging::Again>,
    remote: Option<Arc<suggest_remote_ai::Remote>>,
}

impl Default for Suggestions {
    /// The default local method.
    fn default() -> Self {
        Self::new(Some(suggest_local_ai::in_use()))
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
            again: Arc::default(),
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

    pub(crate) fn again(&self) -> &Arc<crate::staging::Again> {
        &self.again
    }

    /// Once nothing is being suggested again in the background.
    pub async fn settled(&self) {
        self.again.settled().await;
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

    /// The levels, trained on the ledger as it is now.
    pub(crate) async fn levels(&self, db: &mut PgConnection) -> Result<Levels, Problem> {
        if self.local.is_none() && self.remote.is_none() {
            return Ok(Levels::default());
        }
        let history = Arc::new(history(db).await?);
        let local = self.train(db, &history).await?;
        let remote = match self.remote.clone() {
            Some(r) => {
                let catalog = catalog(db).await?;
                let (history, local) = (history.clone(), local.clone());
                let level =
                    tokio::task::spawn_blocking(move || r.level(&history, &catalog, local, IN_USE))
                        .await
                        .map_err(|_| Problem::internal())?;
                Some(Arc::new(level))
            }
            None => None,
        };
        Ok(Levels {
            history,
            local,
            remote,
        })
    }
}

/// The stack's levels, for one state of the ledger.
#[derive(Clone, Default)]
pub(crate) struct Levels {
    history: Arc<History>,
    local: Option<Arc<dyn Suggester>>,
    remote: Option<Arc<suggest_remote_ai::Level>>,
}

/// The levels' places in the stack. Remote AI's answers from before come
/// after.
const LOCAL: usize = 0;
const REMOTE: usize = 1;

impl Levels {
    /// How many rows remote AI is asked about at once.
    pub(crate) fn at_once(&self) -> usize {
        self.remote.as_ref().map_or(1, |r| r.concurrency())
    }

    /// Remote AI's answers to these questions, in order; `None` if it
    /// failed.
    pub(crate) async fn ask(
        &self,
        questions: &[Question],
    ) -> Result<Option<Vec<Proposal>>, Problem> {
        let Some(remote) = self.remote.clone() else {
            return Ok(None);
        };
        let rows: Vec<Row> = questions.iter().map(|q| q.asked.clone()).collect();
        tokio::task::spawn_blocking(move || {
            let answers = remote.labels(&rows);
            (!remote.stopped()).then_some(answers)
        })
        .await
        .map_err(|_| Problem::internal())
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
                label: Label::parse(&a.label)?,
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

/// Suggests the account of a statement that has none of its own.
pub(crate) async fn account(
    db: &mut PgConnection,
    levels: &Levels,
    import_id: Uuid,
    file_name: Option<&str>,
    s: &StatementRow,
) -> Result<Option<AccountSuggestion>, Problem> {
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
    let mut stack: Vec<Arc<dyn Suggester>> = Vec::new();
    stack.extend(levels.local.clone());
    stack.extend(levels.remote.clone().map(|r| r as Arc<dyn Suggester>));
    let owned = stack.clone();
    let pick = tokio::task::spawn_blocking(move || {
        let refs: Vec<&dyn Suggester> = owned.iter().map(AsRef::as_ref).collect();
        stack::account(&refs, &statement)
    })
    .await
    .map_err(|_| Problem::internal())?;
    Ok(match pick {
        Some(p) => Some(AccountSuggestion {
            account_id: p.guess.value,
            suggester_id: suggester_id(db, stack[p.level].as_ref()).await?,
            confidence: per_mille(p.guess.confidence),
            reason: p.guess.reason,
        }),
        None => None,
    })
}

/// A row local AI left unsure, to ask remote AI about.
pub(crate) struct Question {
    pub import_id: Uuid,
    pub statement: i16,
    /// The row when it was suggested for, and its statement's account.
    pub staged: RowRow,
    pub account: Option<Uuid>,
    /// What it's asked about might have changed since it last was.
    pub news: bool,
    /// The row with your choices, and what stays suggested, as facts.
    row: Row,
    /// The same, with what local AI settled too.
    asked: Row,
    local: Picks,
    evidence: String,
}

/// What suggesting a statement's labels did.
pub(crate) struct Suggested {
    /// Whether a suggestion shown changed.
    pub changed: bool,
    /// Whether anything recorded did.
    pub written: bool,
    pub unsure: Vec<Question>,
}

/// Has local AI suggest the labels of a statement's rows, replacing what was
/// suggested before; labels you chose are facts, never suggested, and what
/// was suggested for them stays, to be recorded with your choice. `again`:
/// the rows you confirmed, left as they are; for the others a confident
/// suggestion stays too, and counts as a fact for the rest, and remote AI's
/// earlier answers stay until it's asked again. Without it, everything is
/// suggested afresh.
pub(crate) async fn labels(
    db: &mut PgConnection,
    levels: &Levels,
    import_id: Uuid,
    statement: i16,
    again: Option<&HashSet<i32>>,
) -> Result<Suggested, Problem> {
    let (_, s) = store::imports::statements(&mut *db, &[import_id])
        .await?
        .into_iter()
        .find(|(_, s)| s.position == statement)
        .ok_or_else(Problem::internal)?;
    let account = s.effective_account();
    let mut staged =
        store::imports::rows(&mut *db, import_id, Some(statement), None, None, i64::MAX).await?;
    staged.retain(|r| again.is_none_or(|confirmed| !confirmed.contains(&r.position)));
    let positions: Vec<i32> = staged.iter().map(|r| r.position).collect();
    let keys: Vec<(i16, i32)> = positions.iter().map(|p| (statement, *p)).collect();
    let before = store::imports::suggestions(&mut *db, import_id, &keys).await?;
    let on: HashSet<i32> = positions.iter().copied().collect();
    let mut unshown_before = store::imports::unshown(&mut *db, import_id).await?;
    unshown_before.retain(|u| u.statement == statement && on.contains(&u.position));

    let recurring = crate::recurring::due_dates(db).await?;
    let mut candidates = candidates(db, import_id, statement).await?;
    let mut rows: Vec<Row> = staged
        .iter()
        .map(|r| {
            let c = candidates.remove(&r.position).unwrap_or_default();
            row(r, account, c, due(&recurring, s.commodity_id, r))
        })
        .collect();
    let index: HashMap<i32, usize> = positions.iter().copied().zip(0..).collect();
    if again.is_some() {
        for k in before
            .iter()
            .filter(|k| k.confidence >= store::imports::CONFIDENT)
        {
            let (row, label) = (&mut rows[index[&k.position]], Label::parse(&k.label));
            if let Some(l) = label
                && row.facts.get(l).is_none()
                && still_due(row, l, k.value)
            {
                row.facts.set(l, kept_value(k, l));
            }
        }
    }
    let settled = |position: i32, label: &str| {
        Label::parse(label).is_some_and(|l| rows[index[&position]].facts.get(l).is_some())
    };
    let mut items: Vec<SuggestionRow> = before
        .iter()
        .filter(|s| settled(s.position, &s.label))
        .cloned()
        .collect();
    let mut unshown: Vec<UnshownRow> = unshown_before
        .iter()
        .filter(|u| settled(u.position, &u.label))
        .cloned()
        .collect();

    let (earlier, mut ids) = if again.is_some() {
        remembered(db, levels, &before, &unshown_before, &index, &rows).await?
    } else {
        (HashMap::new(), vec![None, None])
    };
    let marks: HashMap<i32, String> = store::imports::asked(&mut *db, import_id, statement)
        .await?
        .into_iter()
        .collect();
    let (mut picks, mut open) = (Vec::with_capacity(rows.len()), Vec::new());
    let (own, earlier) = (Arc::new(rows.clone()), Arc::new(earlier));
    jobs::phase(JobPhase::Suggesting, rows.len()).await;
    for start in (0..rows.len()).step_by(AT_ONCE) {
        let some = start..rows.len().min(start + AT_ONCE);
        let n = some.len();
        let (stack, own, earlier) = (levels.clone(), own.clone(), earlier.clone());
        let (p, o) = tokio::task::spawn_blocking(move || suggest(&stack, &own, &some, &earlier))
            .await
            .map_err(|_| Problem::internal())?;
        picks.extend(p);
        open.extend(o);
        jobs::step(n).await;
    }
    for (r, p) in staged.iter().zip(picks) {
        let at = (statement, r.position);
        let local = levels.local.as_deref();
        let (mut shown, mut others) = answers(db, at, p, &mut ids, [local, None]).await?;
        items.append(&mut shown);
        unshown.append(&mut others);
    }
    let sorted = |v: &[SuggestionRow]| {
        let mut v = v.to_vec();
        v.sort_by(|a, b| (a.position, &a.label).cmp(&(b.position, &b.label)));
        v
    };
    let changed = sorted(&before) != sorted(&items);
    if changed {
        store::imports::set_suggestions(db, import_id, statement, &positions, &items).await?;
    }
    let sorted = |v: &[UnshownRow]| {
        let mut v = v.to_vec();
        v.sort_by(|a, b| {
            (a.position, &a.label, a.suggester_id).cmp(&(b.position, &b.label, b.suggester_id))
        });
        v
    };
    let also = sorted(&unshown_before) != sorted(&unshown);
    if also {
        store::imports::set_unshown(db, import_id, statement, &positions, &unshown).await?;
    }
    let unsure = open
        .into_iter()
        .map(|o| {
            let staged = staged[o.index].clone();
            Question {
                import_id,
                statement,
                news: marks.get(&staged.position) != Some(&o.evidence),
                staged,
                account,
                row: rows[o.index].clone(),
                asked: o.asked,
                local: o.local,
                evidence: o.evidence,
            }
        })
        .collect();
    Ok(Suggested {
        changed,
        written: changed || also,
        unsure,
    })
}

/// Records remote AI's answer about a row, instead of its answers from
/// before.
pub(crate) async fn answered(
    db: &mut PgConnection,
    levels: &Levels,
    q: &Question,
    answer: &Proposal,
) -> Result<(), Problem> {
    let (id, statement, position) = (q.import_id, q.statement, q.staged.position);
    let mut picks = q.local.clone();
    stack::take(&mut picks, REMOTE, &q.asked, answer);
    stack::finish(&q.row, &mut picks, &levels.history.accounts);
    let settled = |label: &str| Label::parse(label).is_some_and(|l| q.row.facts.get(l).is_some());
    let mut items = store::imports::suggestions(&mut *db, id, &[(statement, position)]).await?;
    items.retain(|s| settled(&s.label));
    let mut unshown = store::imports::unshown(&mut *db, id).await?;
    unshown.retain(|u| (u.statement, u.position) == (statement, position) && settled(&u.label));
    let by = [
        levels.local.as_deref(),
        levels.remote.as_deref().map(|r| r as &dyn Suggester),
    ];
    let at = (statement, position);
    let (shown, others) = answers(db, at, picks, &mut [None, None], by).await?;
    items.extend(shown);
    unshown.extend(others);
    store::imports::set_suggestions(db, id, statement, &[position], &items).await?;
    store::imports::set_unshown(db, id, statement, &[position], &unshown).await?;
    store::imports::set_asked(&mut *db, id, statement, position, &q.evidence).await?;
    Ok(())
}

/// Rows suggested for between two reports of progress.
const AT_ONCE: usize = 250;

/// A row still open after local AI.
struct Open {
    index: usize,
    asked: Row,
    local: Picks,
    evidence: String,
}

/// An answer remote AI gave before: the suggester's place among the IDs, and
/// what it said.
type Earlier = HashMap<usize, Vec<(usize, Proposal)>>;

/// What local AI and remote AI's earlier answers suggest for each of `some`
/// of the rows, and those of them remote AI could tell more about.
fn suggest(
    levels: &Levels,
    all: &[Row],
    some: &Range<usize>,
    earlier: &Earlier,
) -> (Vec<Picks>, Vec<Open>) {
    let rows = &all[some.clone()];
    let accounts = &levels.history.accounts;
    let mut picks = vec![Picks::default(); rows.len()];
    if let Some(local) = &levels.local {
        let (which, asked): (Vec<usize>, Vec<Row>) =
            stack::open(rows, &picks, accounts).into_iter().unzip();
        for ((i, row), p) in which.into_iter().zip(&asked).zip(local.labels(&asked)) {
            stack::take(&mut picks[i], LOCAL, row, &p);
        }
    }
    let mut past: HashMap<Uuid, Vec<&suggest::Example>> = HashMap::new();
    if levels.remote.is_some() {
        for e in &levels.history.examples {
            past.entry(e.transaction).or_default().push(e);
        }
    }
    let mut open = Vec::new();
    for (index, asked) in stack::open(rows, &picks, accounts) {
        let local = picks[index].clone();
        for (level, p) in earlier.get(&(some.start + index)).into_iter().flatten() {
            stack::take(&mut picks[index], *level, &asked, p);
        }
        if levels.remote.is_some() {
            open.push(Open {
                index: some.start + index,
                evidence: evidence(levels, &past, &asked),
                asked,
                local,
            });
        }
    }
    for (row, p) in rows.iter().zip(&mut picks) {
        stack::finish(row, p, accounts);
    }
    (picks, open)
}

/// What could change remote AI's answer about a row, as a hash: what the past
/// transactions most like it say, its potential transfer matches, and what it
/// could pay. One more transaction like those before says nothing new.
fn evidence(levels: &Levels, past: &HashMap<Uuid, Vec<&suggest::Example>>, row: &Row) -> String {
    let similar = levels
        .local
        .as_ref()
        .map(|l| l.similar(row, SIMILAR))
        .unwrap_or_default();
    let said = similar
        .iter()
        .filter_map(|t| past.get(t))
        .flatten()
        .map(|e| {
            // Without numbers: they're each one's own.
            let words = e.text().split_whitespace();
            let words: Vec<&str> = words
                .filter(|w| !w.contains(|c: char| c.is_ascii_digit()))
                .collect();
            format!("{words:?} {:?}", e.labels)
        });
    let transfers = row
        .transfer_candidates
        .iter()
        .map(|c| format!("transfer {} {}", c.account, c.date));
    let due = row
        .due
        .iter()
        .map(|d| format!("due {} {}", d.recurring, d.date));
    let all: BTreeSet<String> = said.chain(transfers).chain(due).collect();
    let mut hash = Sha256::new();
    for line in all {
        hash.update(line);
        hash.update("\n");
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Remote AI's answers from before, by row, where they still apply, and the
/// suggesters' IDs, by level: theirs come after the stack's own.
async fn remembered(
    db: &mut PgConnection,
    levels: &Levels,
    shown: &[SuggestionRow],
    unshown: &[UnshownRow],
    index: &HashMap<i32, usize>,
    rows: &[Row],
) -> Result<(Earlier, Vec<Option<Uuid>>), Problem> {
    let mut ids: Vec<Option<Uuid>> = vec![None, None];
    let mut earlier = Earlier::new();
    let mut by: Vec<Uuid> = shown.iter().map(|s| s.suggester_id).collect();
    by.extend(unshown.iter().map(|u| u.suggester_id));
    by.sort_unstable();
    by.dedup();
    let mut names = HashMap::new();
    for s in store::imports::suggesters(&mut *db, &by).await? {
        if s.kind == suggest::Kind::Remote.as_str() {
            names.insert(s.id, (ids.len(), s.name));
            ids.push(Some(s.id));
        }
    }
    let accounts: HashSet<Uuid> = levels.history.accounts.iter().map(|a| a.id).collect();
    let shown = shown.iter().map(|s| {
        let value = s.account_id.map_or_else(|| s.value.into(), Value::Account);
        (s.position, &s.label, s.suggester_id, value, s.confidence)
    });
    let unshown = unshown.iter().map(|u| {
        let value = match u.value {
            Some(a) if accounts.contains(&a) => Value::Account(a),
            v => v.into(),
        };
        (u.position, &u.label, u.suggester_id, value, u.confidence)
    });
    for (position, label, suggester, value, confidence) in shown.chain(unshown) {
        let (Some((level, name)), Some(label)) = (names.get(&suggester), Label::parse(label))
        else {
            continue;
        };
        let i = index[&position];
        if !still_due(&rows[i], label, value.id()) {
            continue;
        }
        let mut p = Proposal::default();
        p.set(
            label,
            Some(Guess {
                value,
                confidence: u16::try_from(confidence).unwrap_or(0),
                reason: suggest_remote_ai::reason(name, u16::try_from(confidence).unwrap_or(0)),
            }),
        );
        earlier.entry(i).or_default().push((*level, p));
    }
    Ok((earlier, ids))
}

/// A row's picks as they're stored, shown or not. `ids`: the suggesters' by
/// level, filled in from `by` as they're needed.
async fn answers(
    db: &mut PgConnection,
    (statement, position): (i16, i32),
    mut picks: Picks,
    ids: &mut [Option<Uuid>],
    by: [Option<&dyn Suggester>; 2],
) -> Result<(Vec<SuggestionRow>, Vec<UnshownRow>), Problem> {
    let (mut items, mut unshown) = (Vec::new(), Vec::new());
    let others = std::mem::take(&mut picks.others);
    let picked = Label::ALL
        .into_iter()
        .filter_map(|l| picks.get(l).map(|pick| (l, pick.clone(), true)));
    for (l, pick, best) in picked.chain(others.into_iter().map(|(l, o)| (l, o, false))) {
        let id = match ids[pick.level] {
            Some(id) => id,
            None => {
                let s = by[pick.level].ok_or_else(Problem::internal)?;
                *ids[pick.level].insert(suggester_id(db, s).await?)
            }
        };
        let value = pick.guess.value;
        let confidence = per_mille(pick.guess.confidence);
        // A purpose names someone and a category something; "none" is
        // neither. Most rows pay nothing recurring: it goes unsaid.
        if best && (l == Label::Counterparty || value.id().is_some()) {
            items.push(SuggestionRow {
                statement,
                position,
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
                position,
                label: l.as_str().to_owned(),
                suggester_id: id,
                value: value.id().or(value.account()),
                confidence,
            });
        }
    }
    Ok((items, unshown))
}

/// The recurring expenses or income a row may pay.
fn due(recurring: &[suggest::Recurring], commodity: Uuid, r: &RowRow) -> Vec<Due> {
    suggest::due(
        recurring,
        Some(commodity),
        r.date,
        r.amount,
        r.match_transaction_id,
    )
}

/// Whether a suggested value can still be: something recurring may have been
/// paid or changed since.
fn still_due(row: &Row, label: Label, value: Option<Uuid>) -> bool {
    label != Label::Recurring
        || value.is_none()
        || row.due.iter().any(|d| Some(d.recurring) == value)
}

/// Drops, from these statements, suggestions to pay what's no longer due, and
/// returns the imports that had one.
pub(crate) async fn forget_paid(
    db: &mut PgConnection,
    statements: &[(Uuid, i16)],
) -> Result<HashSet<Uuid>, Problem> {
    let mut changed = HashSet::new();
    let recurring = crate::recurring::due_dates(db).await?;
    let imports: Vec<Uuid> = statements.iter().map(|s| s.0).collect();
    for (import, s) in store::imports::statements(&mut *db, &imports).await? {
        let rows =
            store::imports::rows(&mut *db, import, Some(s.position), None, None, i64::MAX).await?;
        let keys: Vec<(i16, i32)> = rows.iter().map(|r| (s.position, r.position)).collect();
        let suggested = store::imports::suggestions(&mut *db, import, &keys).await?;
        let paid: Vec<i32> = suggested
            .iter()
            .filter(|k| k.label == Label::Recurring.as_str())
            .filter(|k| {
                rows.iter()
                    .find(|r| r.position == k.position)
                    .is_some_and(|r| {
                        !r.chosen.contains(&k.label)
                            && !due(&recurring, s.commodity_id, r)
                                .iter()
                                .any(|d| Some(d.recurring) == k.value)
                    })
            })
            .map(|k| k.position)
            .collect();
        if paid.is_empty() {
            continue;
        }
        let left: Vec<SuggestionRow> = suggested
            .into_iter()
            .filter(|k| paid.contains(&k.position) && k.label != Label::Recurring.as_str())
            .collect();
        store::imports::set_suggestions(db, import, s.position, &paid, &left).await?;
        changed.insert(import);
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
