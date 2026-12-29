//! Running the suggestion stack on staged files.
//! The levels are suggesters ([`suggest::Suggester`]), in order: the
//! configured local method, trained on the ledger as it is and kept until
//! the ledger changes, then remote AI if configured, shown the local
//! method's evidence. Which recurring expense or income a row pays is a
//! question of its own ([`Matcher`]), and its answer helps with the rest.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use sqlx::PgConnection;
use store::imports::{AccountSuggestion, RowRow, StagedSplit, StatementRow, SuggestionRow};
use suggest::{
    CERTAIN, CONFIDENT, Candidate, Facts, Guess, History, Identity, Kind, Label, Method, Row,
    Statement, StatementKind, Suggester, Value, stack,
};
use suggest_local_ai::recurring::{Matcher, Paid};
use suggest_remote_ai::Due;
use time::Date;
use uuid::Uuid;

use crate::problem::Problem;
use crate::recurring;

/// A trained suggester, and what it was trained on (the method's ID and
/// the history's snapshot).
type Trained = Option<(String, Arc<dyn Suggester>)>;

/// The least sure an item is suggested: short of it, a row pays nothing
/// recurring.
const LIKELY: u16 = 500;

/// The levels, ready to suggest.
#[derive(Default)]
pub(crate) struct Levels {
    /// For every label but `recurring`, in order.
    stack: Vec<Arc<dyn Suggester>>,
    /// What's recurring, and what paid it; `None` if there's nothing.
    recurring: Option<Arc<Matcher>>,
    /// Whether the matcher's own guesses count: with local AI off, it only
    /// says what remote AI is asked about.
    local: bool,
    remote: Option<Arc<suggest_remote_ai::Level>>,
}

/// The suggestion stack's configuration, and the trained local method.
#[derive(Clone)]
pub struct Suggestions {
    local: Option<&'static dyn Method>,
    /// The local method trained on a snapshot of the history.
    trained: Arc<Mutex<Trained>>,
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

    /// The levels, in order, trained on the ledger as it is now.
    pub(crate) async fn levels(&self, db: &mut PgConnection) -> Result<Levels, Problem> {
        let mut levels = Levels {
            local: self.local.is_some(),
            ..Levels::default()
        };
        if self.local.is_none() && self.remote.is_none() {
            return Ok(levels);
        }
        let history = Arc::new(history(db).await?);
        let mut local: Option<Arc<dyn Suggester>> = None;
        if let Some(method) = self.local {
            let trained = self.trained.clone();
            let history = history.clone();
            let model = tokio::task::spawn_blocking(move || {
                let key = format!("{}/{}", method.id(), history.snapshot());
                if let Ok(t) = trained.lock()
                    && let Some((k, m)) = t.as_ref()
                    && *k == key
                {
                    return m.clone();
                }
                let m: Arc<dyn Suggester> = Arc::from(method.train(&history));
                if let Ok(mut t) = trained.lock() {
                    *t = Some((key, m.clone()));
                }
                m
            })
            .await
            .map_err(|_| Problem::internal())?;
            levels.stack.push(model.clone());
            local = Some(model);
        }
        if let Some(r) = self.remote.clone() {
            let catalog = catalog(db).await?;
            let level = tokio::task::spawn_blocking(move || r.level(&history, &catalog, local))
                .await
                .map_err(|_| Problem::internal())?;
            let level = Arc::new(level);
            levels.stack.push(level.clone());
            levels.remote = Some(level);
        }
        levels.recurring = matcher(db).await?;
        Ok(levels)
    }
}

/// The recurring matcher, going by the ledger as it is now.
async fn matcher(db: &mut PgConnection) -> Result<Option<Arc<Matcher>>, Problem> {
    let tracked = recurring::tracked(&mut *db, None).await?;
    if tracked.is_empty() {
        return Ok(None);
    }
    let names = recurring::names(&mut *db).await?;
    let items: Vec<_> = tracked
        .iter()
        .map(|t| t.item(&names))
        .collect::<Result<_, _>>()?;
    let others: Vec<Paid> = store::recurring::loose(&mut *db)
        .await?
        .iter()
        .map(recurring::paid)
        .collect();
    tokio::task::spawn_blocking(move || Some(Arc::new(Matcher::train(items, &others))))
        .await
        .map_err(|_| Problem::internal())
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
    let examples = store::history::examples(&mut *db)
        .await?
        .into_iter()
        .map(|e| suggest::Example {
            transaction: e.transaction_id,
            account: e.account_id,
            date: e.date,
            amount: e.amount,
            description: e.description,
            labels: suggest::Labels {
                counterparty: e
                    .transfer_account_id
                    .map_or_else(|| e.counterparty_id.into(), Value::Account),
                category: e.category_id.into(),
                purpose: e.purpose_id.into(),
            },
        })
        .collect();
    Ok(History { accounts, examples })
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
    })
}

/// The suggester's ID, recorded the first time it's seen.
async fn suggester_id(db: &mut PgConnection, i: &Identity) -> Result<Uuid, Problem> {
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
        },
    )
}

fn row(r: &RowRow, account: Option<Uuid>, transfer_candidates: Vec<Candidate>) -> Row {
    Row {
        account,
        date: r.date,
        amount: r.amount,
        description: r.description.clone(),
        raw: r.raw.clone(),
        facts: facts(r),
        transfer_candidates,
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
    levels: &Levels,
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
        rows: rows.iter().map(|r| row(r, None, Vec::new())).collect(),
    };
    let owned = levels.stack.clone();
    let pick = tokio::task::spawn_blocking(move || {
        let refs: Vec<&dyn Suggester> = owned.iter().map(AsRef::as_ref).collect();
        stack::account(&refs, &statement)
    })
    .await
    .map_err(|_| Problem::internal())?;
    let suggestion = match pick {
        Some(p) => Some(AccountSuggestion {
            account_id: p.guess.value,
            suggester_id: suggester_id(db, levels.stack[p.level].identity()).await?,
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
/// before; labels you chose are facts, never suggested. With `keep`, a
/// confident suggestion stays too, and counts as a fact for the rest. True
/// if a suggestion changed.
pub(crate) async fn labels(
    db: &mut PgConnection,
    levels: &Levels,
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
    let accounts = accounts(db).await?;
    let parts = store::imports::splits(&mut *db, import_id).await?;
    let remote = remote_suggesters(db, &before).await?;
    // What local AI says is recurring is worked out anew: it's quick.
    let mut items: Vec<SuggestionRow> = before
        .iter()
        .filter(|s| keep && s.confidence >= store::imports::CONFIDENT)
        .filter(|s| s.label != RECURRING || remote.contains(&s.suggester_id))
        .cloned()
        .collect();
    let mut dues = Dues::load(levels, &s, &accounts, &staged, &parts, &mut items);
    let mut candidates = candidates(db, import_id, statement).await?;
    let mut rows: Vec<Row> = staged
        .iter()
        .map(|r| {
            let c = candidates.remove(&r.position).unwrap_or_default();
            let mut row = row(r, account, c);
            for k in items.iter().filter(|k| k.position == r.position) {
                if let Some(l) = Label::ALL.into_iter().find(|l| l.as_str() == k.label) {
                    row.facts.set(l, kept_value(k, l));
                }
            }
            row
        })
        .collect();

    // What a row surely pays says what else it is.
    let sides: Vec<Option<Value>> = rows.iter().map(|r| r.facts.counterparty).collect();
    for f in dues.find(&staged, &sides, CONFIDENT).await? {
        let facts = &mut rows[f.row].facts;
        items.extend(dues.suggestions(db, &f, &staged[f.row], facts).await?);
    }

    let owned = levels.stack.clone();
    let asked = rows.clone();
    let yours = accounts.clone();
    let picks = tokio::task::spawn_blocking(move || {
        let refs: Vec<&dyn Suggester> = owned.iter().map(AsRef::as_ref).collect();
        stack::labels(&refs, &asked, &yours)
    })
    .await
    .map_err(|_| Problem::internal())?;

    // Again for the rest, now that their labels may be settled.
    for (row, p) in rows.iter_mut().zip(&picks) {
        for l in Label::ALL {
            if let Some(p) = p.get(l).filter(|p| p.guess.confidence >= CONFIDENT) {
                row.facts.set(l, p.guess.value);
            }
        }
    }
    let sides: Vec<Option<Value>> = rows.iter().map(|r| r.facts.counterparty).collect();
    let mut found = dues.find(&staged, &sides, CONFIDENT).await?;
    found.extend(dues.ask(levels, &staged, &sides, &rows).await?);
    found.extend(dues.find(&staged, &sides, LIKELY).await?);
    for f in found {
        let facts = &mut rows[f.row].facts;
        items.extend(dues.suggestions(db, &f, &staged[f.row], facts).await?);
    }

    let mut ids: Vec<Option<Uuid>> = vec![None; levels.stack.len()];
    for (r, p) in staged.iter().zip(picks) {
        for l in Label::ALL {
            let Some(pick) = p.get(l) else { continue };
            // A purpose names someone and a category something; "none" is
            // neither.
            if matches!(l, Label::Purpose | Label::Category) && pick.guess.value.id().is_none() {
                continue;
            }
            if items
                .iter()
                .any(|k| k.position == r.position && k.label == l.as_str())
            {
                continue;
            }
            let id = match ids[pick.level] {
                Some(id) => id,
                None => {
                    let id = suggester_id(db, levels.stack[pick.level].identity()).await?;
                    ids[pick.level] = Some(id);
                    id
                }
            };
            items.push(SuggestionRow {
                statement,
                position: r.position,
                label: l.as_str().to_owned(),
                value: pick.guess.value.id(),
                account_id: pick.guess.value.account(),
                suggester_id: id,
                confidence: per_mille(pick.guess.confidence),
                reason: pick.guess.reason.chars().take(500).collect(),
            });
        }
    }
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

/// Which of these suggestions' suggesters are remote.
async fn remote_suggesters(
    db: &mut PgConnection,
    of: &[SuggestionRow],
) -> Result<HashSet<Uuid>, Problem> {
    let ids: Vec<Uuid> = of
        .iter()
        .filter(|s| s.label == RECURRING)
        .map(|s| s.suggester_id)
        .collect();
    Ok(store::imports::suggesters(&mut *db, &ids)
        .await?
        .into_iter()
        .filter(|s| s.kind == Kind::Remote.as_str())
        .map(|s| s.id)
        .collect())
}

/// A stored suggestion's value, as a fact.
fn kept_value(s: &SuggestionRow, label: Label) -> Value {
    match (label, s.account_id) {
        (Label::Counterparty, Some(a)) => Value::Account(a),
        _ => s.value.into(),
    }
}

// ---------------------------------------------------------- Recurring ----

const RECURRING: &str = "recurring";

/// The recurring expenses and income a statement's rows can pay: each due
/// date once.
struct Dues {
    matcher: Option<Arc<Matcher>>,
    /// Whether the matcher's own guesses count.
    local: bool,
    commodity: Uuid,
    account: Option<Uuid>,
    accounts: Vec<suggest::Account>,
    /// Those a row pays already, as you chose or as suggested.
    taken: HashSet<(Uuid, Date)>,
    /// Rows, by position, there's nothing (more) to suggest for: they
    /// aren't added, are split, you chose, or one is suggested.
    done: HashSet<i32>,
}

/// What a row pays, as suggested.
struct Found {
    /// Its index.
    row: usize,
    due: Date,
    guess: Guess<Uuid>,
    by: Identity,
}

impl Dues {
    /// `kept`: suggestions that stay, if what they name is still due. Those
    /// that don't are dropped from it.
    fn load(
        levels: &Levels,
        s: &StatementRow,
        accounts: &[suggest::Account],
        staged: &[RowRow],
        parts: &[StagedSplit],
        kept: &mut Vec<SuggestionRow>,
    ) -> Self {
        let mut out = Self {
            matcher: levels.recurring.clone(),
            local: levels.local,
            commodity: s.commodity_id,
            account: s.effective_account(),
            accounts: accounts.to_vec(),
            taken: HashSet::new(),
            done: HashSet::new(),
        };
        let Some(matcher) = out.matcher.clone() else {
            kept.retain(|k| k.label != RECURRING);
            return out;
        };
        for r in staged {
            let mine: Vec<Option<Uuid>> = parts
                .iter()
                .filter(|p| (p.statement, p.position) == (r.statement, r.position))
                .map(|p| p.recurring_id)
                .collect();
            let chosen = r.chosen.iter().any(|c| c == RECURRING);
            let added = r.decision.as_deref() != Some("omit")
                && matches!(r.status.as_str(), "new" | "no_account");
            if !added || chosen || !mine.is_empty() {
                out.done.insert(r.position);
            }
            let pays = if mine.is_empty() {
                vec![r.recurring_id.filter(|_| chosen)]
            } else {
                mine
            };
            for id in pays.into_iter().flatten() {
                if let Some(due) = matcher.closest(id, r.date) {
                    out.taken.insert((id, due));
                }
            }
        }
        kept.retain(|k| {
            k.label != RECURRING
                || (|| {
                    let r = staged.iter().find(|r| r.position == k.position)?;
                    let id = k.value?;
                    let due = matcher.closest(id, r.date)?;
                    (!out.done.contains(&r.position) && out.taken.insert((id, due)))
                        .then(|| out.done.insert(r.position))
                })()
                .is_some()
        });
        out
    }

    /// A row as the matcher sees it, if something can be suggested for it.
    /// `side`: its other side, if that's settled.
    fn open(&self, r: &RowRow, side: Option<Value>) -> Option<Paid> {
        let transfer =
            side.is_some_and(|v| !suggest::labeled(&self.accounts, self.account, r.amount, v));
        (!transfer && !self.done.contains(&r.position)).then(|| Paid {
            date: r.date,
            amount: r.amount.abs(),
            description: r.description.clone(),
            account: self.account,
            commodity: self.commodity,
            income: !r.amount.is_sign_negative(),
            side,
        })
    }

    /// What local AI finds for the rest of the rows, at least this sure.
    async fn find(
        &mut self,
        staged: &[RowRow],
        sides: &[Option<Value>],
        least: u16,
    ) -> Result<Vec<Found>, Problem> {
        let Some(matcher) = self.matcher.clone().filter(|_| self.local) else {
            return Ok(Vec::new());
        };
        let open: Vec<(usize, Paid)> = staged
            .iter()
            .zip(sides)
            .enumerate()
            .filter_map(|(i, (r, side))| Some((i, self.open(r, *side)?)))
            .collect();
        let found = tokio::task::spawn_blocking(move || {
            open.iter()
                .filter_map(|(row, p)| {
                    let m = matcher.matches(p).best?;
                    (m.guess.confidence >= least).then(|| Found {
                        row: *row,
                        due: m.due,
                        guess: m.guess,
                        by: matcher.identity().clone(),
                    })
                })
                .collect()
        })
        .await
        .map_err(|_| Problem::internal())?;
        Ok(self.take(staged, found))
    }

    /// What remote AI says of the rest of the rows, where something that
    /// could be theirs is due.
    async fn ask(
        &mut self,
        levels: &Levels,
        staged: &[RowRow],
        sides: &[Option<Value>],
        rows: &[Row],
    ) -> Result<Vec<Found>, Problem> {
        let (Some(matcher), Some(remote)) = (self.matcher.clone(), levels.remote.clone()) else {
            return Ok(Vec::new());
        };
        let mut which = Vec::new();
        let mut asked = Vec::new();
        for (i, (r, side)) in staged.iter().zip(sides).enumerate() {
            let Some(p) = self.open(r, *side) else {
                continue;
            };
            let m = matcher.matches(&p);
            let dues: Vec<Due> = m
                .worth_asking
                .iter()
                .filter(|(id, o)| !self.taken.contains(&(*id, o.due)))
                .filter_map(|(id, o)| {
                    let item = matcher.item(*id)?;
                    Some(Due {
                        id: *id,
                        name: item.name.clone(),
                        due: o.due,
                        expected: o.expected,
                        counterparty: item.counterparty,
                        category: item.category,
                        payments: item
                            .payments
                            .iter()
                            .map(|p| (p.date, p.amount, p.description.clone()))
                            .collect(),
                    })
                })
                .collect();
            if dues.is_empty() {
                continue;
            }
            let mut row = rows[i].clone();
            if let Some(side) = side {
                row.facts.set(Label::Counterparty, *side);
            }
            let local = m.best.map_or(0, |b| b.guess.confidence);
            which.push((i, if self.local { local } else { 0 }));
            asked.push((row, dues));
        }
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        let (asked, answers) = tokio::task::spawn_blocking(move || {
            let answers = remote.recurring(&asked);
            (asked, answers)
        })
        .await
        .map_err(|_| Problem::internal())?;
        let by = levels.remote.as_ref().map(|r| r.identity().clone());
        let mut found = Vec::new();
        for ((row, local), ((_, dues), answer)) in which.into_iter().zip(asked.iter().zip(answers))
        {
            let Some(g) = answer.filter(|g| g.confidence >= local.max(LIKELY)) else {
                continue;
            };
            let due = g.value.and_then(|id| dues.iter().find(|d| d.id == id));
            let (Some(due), Some(by)) = (due, &by) else {
                // Surer than local AI that it pays none.
                self.done.insert(staged[row].position);
                continue;
            };
            // Never certain about a new price.
            let most = if due.expected == staged[row].amount.abs() {
                CERTAIN
            } else {
                CERTAIN - 1
            };
            found.push(Found {
                row,
                due: due.due,
                guess: Guess {
                    value: due.id,
                    confidence: g.confidence.min(most),
                    reason: g.reason,
                },
                by: by.clone(),
            });
        }
        Ok(self.take(staged, found))
    }

    /// Of those found, the surest for each due date.
    fn take(&mut self, staged: &[RowRow], mut found: Vec<Found>) -> Vec<Found> {
        found.sort_by_key(|f| (std::cmp::Reverse(f.guess.confidence), f.row));
        found.retain(|f| self.taken.insert((f.guess.value, f.due)));
        for f in &found {
            self.done.insert(staged[f.row].position);
        }
        found
    }

    /// What's suggested for a row found to pay something: that, and if
    /// it's sure, what the item says of the labels not settled in `facts`,
    /// which then are.
    async fn suggestions(
        &self,
        db: &mut PgConnection,
        f: &Found,
        r: &RowRow,
        facts: &mut Facts,
    ) -> Result<Vec<SuggestionRow>, Problem> {
        let suggester = suggester_id(db, &f.by).await?;
        let row = |label: &str, value: Uuid, reason: &str| SuggestionRow {
            statement: r.statement,
            position: r.position,
            label: label.to_owned(),
            value: Some(value),
            account_id: None,
            suggester_id: suggester,
            confidence: per_mille(f.guess.confidence),
            reason: reason.chars().take(500).collect(),
        };
        let mut out = vec![row(RECURRING, f.guess.value, &f.guess.reason)];
        let item = self
            .matcher
            .as_ref()
            .and_then(|m| m.item(f.guess.value))
            .filter(|_| f.guess.confidence >= CONFIDENT);
        if let Some(item) = item {
            for (label, value) in [
                (Label::Counterparty, item.counterparty),
                (Label::Category, item.category),
                (Label::Purpose, item.purpose),
            ] {
                if let Some(v) = value.filter(|_| facts.get(label).is_none()) {
                    facts.set(label, Value::Id(v));
                    out.push(row(label.as_str(), v, &format!("as in {}", item.name)));
                }
            }
        }
        Ok(out)
    }
}
