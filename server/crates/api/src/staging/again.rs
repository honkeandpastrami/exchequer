//! Suggesting again on staged files once the ledger or another file changed:
//! in the background, after the last of the changes in a row. A change that
//! begins meanwhile ([`Again::hold`]) ends it, and it starts over after that
//! one: what's asked is never about books that are about to change.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use serde_json::json;
use sqlx::PgConnection;
use store::audit::Action;
use store::imports::RowRow;
use tokio::sync::watch;
use uuid::Uuid;

use super::{ReviewState, rematch, shown, split_rows, staged_statements};
use crate::AppState;
use crate::auth::Principal;
use crate::common::audit;
use crate::jobs::{self, JobPhase};
use crate::problem::Problem;
use crate::suggestions::{self, Levels, Question, Suggested};

/// Who waits for whom.
#[derive(Default)]
struct Turn {
    /// Changes under way.
    held: usize,
    /// Which run is the latest.
    run: u64,
    /// The set the only change since suggested for itself.
    suggested: Option<Uuid>,
}

#[derive(Default)]
pub(crate) struct Again {
    turn: Mutex<Turn>,
    /// How many runs haven't ended.
    running: watch::Sender<usize>,
}

impl Again {
    fn turn(&self) -> std::sync::MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this run is still the one to go on.
    fn goes_on(&self, run: u64) -> bool {
        let t = self.turn();
        t.held == 0 && t.run == run
    }

    pub(crate) async fn settled(&self) {
        let _ = self.running.subscribe().wait_for(|n| *n == 0).await;
    }
}

/// A change under way: nothing is suggested in the background until it's
/// dropped, and then everything is again, but for the set it did itself.
pub(crate) struct Held {
    state: AppState,
    principal: Principal,
    /// Which run this change made the latest, if no other was under way.
    alone: Option<u64>,
}

impl Held {
    /// The change suggested for this set, and is saved.
    pub(crate) fn did(&self, set: Uuid) {
        let mut t = self.state.suggestions.again().turn();
        if self.alone == Some(t.run) {
            t.suggested = Some(set);
        }
    }
}

pub(crate) fn hold(state: &AppState, principal: Principal) -> Held {
    let mut t = state.suggestions.again().turn();
    t.suggested = None;
    t.held += 1;
    t.run += 1;
    let alone = (t.held == 1).then_some(t.run);
    Held {
        state: state.clone(),
        principal,
        alone,
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let again = self.state.suggestions.again().clone();
        let (run, suggested) = {
            let mut t = again.turn();
            t.held -= 1;
            if t.held > 0 {
                return;
            }
            (t.run, t.suggested)
        };
        again.running.send_modify(|n| *n += 1);
        let (state, principal) = (self.state.clone(), self.principal);
        tokio::spawn(async move {
            if let Err(e) = everything(&state, principal, run, suggested).await {
                tracing::error!(
                    error = e.title,
                    "staged files couldn't be suggested for again"
                );
            }
            again.running.send_modify(|n| *n -= 1);
        });
    }
}

/// Suggests again on every staged file but `except`: first local AI, then
/// remote AI about the rows that could gain from it.
async fn everything(
    state: &AppState,
    principal: Principal,
    run: u64,
    except: Option<Uuid>,
) -> Result<(), Problem> {
    let goes_on = || state.suggestions.again().goes_on(run);
    let (statements, levels) = {
        let mut db = state.pool.acquire().await?;
        let statements = staged_statements(&mut db, except).await?;
        if statements.is_empty() || !goes_on() {
            return Ok(());
        }
        (statements, state.suggestions.levels(&mut db).await?)
    };
    let mut questions = Vec::new();
    for (import, statement) in statements {
        if !goes_on() {
            return Ok(());
        }
        let mut tx = state.pool.begin().await?;
        if store::imports::lock(&mut *tx, import).await?.is_none() {
            continue;
        }
        let done = labels(&mut tx, &levels, import, statement).await?;
        if done.changed {
            store::imports::touch(&mut *tx, import).await?;
        }
        if done.written {
            note(&mut tx, principal, import).await?;
        }
        tx.commit().await?;
        questions.extend(done.unsure.into_iter().filter(|q| q.news));
    }
    // A row suggested to be Cash is never paired.
    let mut tx = state.pool.begin().await?;
    store::imports::lock_all(&mut *tx).await?;
    for import in rematch(&mut tx, &HashSet::new()).await? {
        note(&mut tx, principal, import).await?;
    }
    let questions = worth_asking(&mut tx, questions).await?;
    tx.commit().await?;
    ask(state, principal, &levels, &questions, goes_on).await
}

/// Has local AI suggest a statement's labels again, except on the rows you
/// confirmed.
pub(super) async fn labels(
    db: &mut PgConnection,
    levels: &Levels,
    import: Uuid,
    statement: i16,
) -> Result<Suggested, Problem> {
    let rows =
        store::imports::rows(&mut *db, import, Some(statement), None, None, i64::MAX).await?;
    let confirmed: HashSet<i32> = shown(db, import, rows)
        .await?
        .iter()
        .filter(|r| r.confirmed)
        .map(|r| r.position)
        .collect();
    suggestions::labels(db, levels, import, statement, Some(&confirmed)).await
}

/// Those whose row will be added with the labels suggested: not left out, and
/// not split.
async fn worth_asking(
    db: &mut PgConnection,
    questions: Vec<Question>,
) -> Result<Vec<Question>, Problem> {
    let mut out: Vec<Question> = Vec::new();
    let mut skip: HashSet<(Uuid, i16, i32)> = HashSet::new();
    let imports: HashSet<Uuid> = questions.iter().map(|q| q.import_id).collect();
    for import in imports {
        let rows = store::imports::rows(&mut *db, import, None, None, None, i64::MAX).await?;
        for r in shown(db, import, rows).await? {
            if r.state == ReviewState::Omitted || !r.splits.is_empty() {
                skip.insert((import, r.statement, r.position));
            }
        }
    }
    for q in questions {
        if !skip.contains(&(q.import_id, q.statement, q.staged.position)) {
            out.push(q);
        }
    }
    Ok(out)
}

/// Asks remote AI while the request that changed the rows waits. They're
/// saved: if it fails, they only lack its answers.
pub(super) async fn ask_now(
    state: &AppState,
    principal: Principal,
    levels: &Levels,
    questions: &[Question],
) {
    if !questions.is_empty() {
        jobs::phase(JobPhase::Asking, questions.len()).await;
    }
    if let Err(e) = ask(state, principal, levels, questions, || true).await {
        tracing::error!(error = e.title, "remote AI's answers couldn't be recorded");
    }
}

/// Asks remote AI, a few rows at a time, and records each answer unless its
/// row changed since: it's about what you had then. It stops when `goes_on`
/// says so, or if remote AI fails.
async fn ask(
    state: &AppState,
    principal: Principal,
    levels: &Levels,
    questions: &[Question],
    goes_on: impl Fn() -> bool,
) -> Result<(), Problem> {
    for some in questions.chunks(levels.at_once()) {
        if !goes_on() {
            return Ok(());
        }
        let Some(answers) = levels.ask(some).await? else {
            return Ok(());
        };
        let mut answers = some.iter().zip(answers).peekable();
        while let Some(import) = answers.peek().map(|(q, _)| q.import_id) {
            let mut tx = state.pool.begin().await?;
            let there = store::imports::lock(&mut *tx, import).await?.is_some();
            if !goes_on() {
                return Ok(());
            }
            let mut recorded = false;
            while let Some((q, answer)) = answers.next_if(|(q, _)| q.import_id == import) {
                if there && as_asked(&mut tx, q).await? {
                    suggestions::answered(&mut tx, levels, q, &answer).await?;
                    recorded = true;
                }
            }
            if recorded {
                store::imports::touch(&mut *tx, import).await?;
                note(&mut tx, principal, import).await?;
            }
            tx.commit().await?;
        }
        jobs::step(some.len()).await;
    }
    Ok(())
}

/// Whether a question's row is still what it was asked about.
async fn as_asked(db: &mut PgConnection, q: &Question) -> Result<bool, Problem> {
    let at = |r: &RowRow| r.position == q.staged.position;
    let after = Some((q.statement, q.staged.position - 1));
    let now = store::imports::rows(&mut *db, q.import_id, Some(q.statement), None, after, 1)
        .await?
        .into_iter()
        .find(at);
    let account = store::imports::statements(&mut *db, &[q.import_id])
        .await?
        .into_iter()
        .find(|(_, s)| s.position == q.statement)
        .and_then(|(_, s)| s.effective_account());
    let split = split_rows(db, q.import_id)
        .await?
        .contains_key(&(q.statement, q.staged.position));
    // What you set, and what it matches.
    let of = |r: &RowRow| {
        (
            (r.decision.clone(), r.chosen.clone(), r.confirmed.clone()),
            (r.counterparty_id, r.transfer_account_id),
            (r.category_id, r.purpose_id, r.recurring_id),
            r.match_transaction_id,
        )
    };
    Ok(now.is_some_and(|r| of(&r) == of(&q.staged)) && account == q.account && !split)
}

/// Records that a set was worked out again.
async fn note(db: &mut PgConnection, principal: Principal, import: Uuid) -> Result<(), Problem> {
    let what = json!({ "refresh": true });
    let action = Action::Update;
    audit(
        db,
        principal,
        action,
        "staged_import",
        import,
        None,
        Some(&what),
    )
    .await
}
