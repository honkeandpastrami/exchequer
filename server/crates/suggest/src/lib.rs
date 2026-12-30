//! Suggestions: what a bank row is (its counterparty,
//! category, purpose, and what it pays that's recurring) and which account a statement is for.
//!
//! Every suggester implements [`Suggester`], whatever it is: a local method
//! or a remote model. A local method ([`Method`]) is trained from the
//! ledger's labeled history into a suggester; methods are interchangeable, so
//! replacing one is a configuration change, and each suggestion names the
//! exact suggester that made it ([`Identity`]). [`stack`] combines the levels;
//! [`evaluation`] compares versions of them on the ledger's own past.
//!
//! Confidences are per mille ([`CONFIDENT`] is 0.9); nothing here is a float.
//! Every level's tunable parameters are in its crate's `params`; these are
//! the shared ones.

use std::collections::HashMap;

use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use time::Date;
use uuid::Uuid;

pub mod evaluation;
pub mod params;
pub mod stack;

pub use params::{CERTAIN, CONFIDENT, TRANSFER_DAYS};

/// What a row is labeled with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Label {
    Counterparty,
    Category,
    Purpose,
    Recurring,
}

impl Label {
    pub const ALL: [Self; 4] = [
        Self::Counterparty,
        Self::Category,
        Self::Purpose,
        Self::Recurring,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Counterparty => "counterparty",
            Self::Category => "category",
            Self::Purpose => "purpose",
            Self::Recurring => "recurring",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }
}

/// A label's value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Value {
    /// "None": an unknown counterparty, no category or purpose, or nothing
    /// recurring.
    #[default]
    None,
    /// A counterparty, category, party or recurring expense or income, by ID.
    Id(Uuid),
    /// For the counterparty only: one of your accounts, so the row is a
    /// transfer.
    Account(Uuid),
}

impl Value {
    /// What [`Self::Id`] names, if it's one.
    #[must_use]
    pub fn id(self) -> Option<Uuid> {
        match self {
            Self::Id(id) => Some(id),
            _ => None,
        }
    }

    /// The account, if it's a transfer.
    #[must_use]
    pub fn account(self) -> Option<Uuid> {
        match self {
            Self::Account(id) => Some(id),
            _ => None,
        }
    }
}

impl From<Option<Uuid>> for Value {
    fn from(id: Option<Uuid>) -> Self {
        id.map_or(Self::None, Self::Id)
    }
}

/// One value per label.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Labels {
    pub counterparty: Value,
    pub category: Value,
    pub purpose: Value,
    /// The recurring expense or income it pays.
    pub recurring: Value,
}

impl Labels {
    #[must_use]
    pub fn get(&self, label: Label) -> Value {
        match label {
            Label::Counterparty => self.counterparty,
            Label::Category => self.category,
            Label::Purpose => self.purpose,
            Label::Recurring => self.recurring,
        }
    }
}

/// Labels already settled for a row (by you, or confidently by an earlier
/// level): a suggester proposes the others consistently with them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Facts {
    pub counterparty: Option<Value>,
    pub category: Option<Value>,
    pub purpose: Option<Value>,
    pub recurring: Option<Value>,
}

impl Facts {
    #[must_use]
    pub fn get(&self, label: Label) -> Option<Value> {
        match label {
            Label::Counterparty => self.counterparty,
            Label::Category => self.category,
            Label::Purpose => self.purpose,
            Label::Recurring => self.recurring,
        }
    }

    pub fn set(&mut self, label: Label, value: Value) {
        let slot = match label {
            Label::Counterparty => &mut self.counterparty,
            Label::Category => &mut self.category,
            Label::Purpose => &mut self.purpose,
            Label::Recurring => &mut self.recurring,
        };
        *slot = Some(value);
    }

    /// Whether `labels` agree with every fact.
    #[must_use]
    pub fn admit(&self, labels: &Labels) -> bool {
        Label::ALL
            .into_iter()
            .all(|l| self.get(l).is_none_or(|v| v == labels.get(l)))
    }

    #[must_use]
    pub fn all_settled(&self) -> bool {
        Label::ALL.into_iter().all(|l| self.get(l).is_some())
    }
}

/// Which level a suggester belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Local,
    Remote,
}

impl Kind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// The exact system that made a suggestion: two suggesters with the same
/// identity make the same suggestions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub kind: Kind,
    pub name: String,
    pub version: String,
    /// Whatever else identifies it, e.g. the data a local method learned
    /// from. A JSON object.
    pub details: serde_json::Value,
}

/// One of your accounts, as a suggester sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: Uuid,
    /// `checking`, `credit_card`, …
    pub kind: String,
    pub owner: Uuid,
    /// Checking, savings, cards and cash; not investments.
    pub liquid: bool,
    pub archived: bool,
}

/// Whether a row's category and purpose apply, given its other side: not for a
/// transfer between your accounts, unless one is liquid and the other isn't
/// (then it's an expense or income). Unknown accounts count as liquid.
#[must_use]
pub fn labeled(accounts: &[Account], row: Option<Uuid>, amount: Decimal, other: Value) -> bool {
    let Value::Account(other) = other else {
        return true;
    };
    let liquid = |id: Option<Uuid>| {
        id.is_none_or(|id| {
            accounts
                .iter()
                .find(|a| a.id == id)
                .is_none_or(|a| a.liquid)
        })
    };
    // Money leaves the row's account when its amount is negative.
    let (from, to) = if amount.is_sign_negative() {
        (row, Some(other))
    } else {
        (Some(other), row)
    };
    liquid(from) != liquid(to)
}

/// A labeled transaction from the ledger: one of your accounts and the
/// outside, as an imported row becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Example {
    pub transaction: Uuid,
    pub account: Uuid,
    pub date: Date,
    /// Signed, as the account's statement shows it: positive into it.
    pub amount: Decimal,
    pub description: String,
    /// The bank's own text, if it came with a bank row: the description may
    /// have been edited, and a transfer's is one side's.
    pub bank: Option<String>,
    /// What the bank file said about it, as a [`Row::raw`].
    pub raw: serde_json::Value,
    pub labels: Labels,
}

impl Example {
    /// What a bank row is compared with.
    #[must_use]
    pub fn text(&self) -> &str {
        self.bank.as_deref().unwrap_or(&self.description)
    }
}

/// What a local method learns from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    pub accounts: Vec<Account>,
    pub examples: Vec<Example>,
    pub recurring: Vec<Recurring>,
    /// Counterparties' names.
    pub names: Vec<(Uuid, String)>,
    /// What was suggested for the examples, and wrong.
    pub corrections: Vec<Correction>,
}

/// A wrong value suggested for a transaction's label; its example has the
/// right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Correction {
    pub transaction: Uuid,
    pub label: Label,
    pub wrong: Value,
}

/// What was suggested for a committed transaction's label. An account's ID is
/// a transfer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub transaction: Uuid,
    pub label: Label,
    pub suggested: Option<Uuid>,
}

/// The answers that differ from what the transactions, among `examples`, have
/// now.
#[must_use]
pub fn corrections(
    accounts: &[Uuid],
    examples: &[Example],
    answers: impl IntoIterator<Item = Answer>,
) -> Vec<Correction> {
    // A transfer's two sides: either's label is right.
    let mut labels: HashMap<Uuid, Vec<Labels>> = HashMap::new();
    for e in examples {
        labels.entry(e.transaction).or_default().push(e.labels);
    }
    answers
        .into_iter()
        .filter_map(|a| {
            let wrong = match a.suggested {
                Some(id) if accounts.contains(&id) => Value::Account(id),
                id => id.into(),
            };
            let sides = labels.get(&a.transaction)?;
            sides
                .iter()
                .all(|l| l.get(a.label) != wrong)
                .then_some(Correction {
                    transaction: a.transaction,
                    label: a.label,
                    wrong,
                })
        })
        .collect()
}

/// A recurring expense or income, and when it's due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recurring {
    pub id: Uuid,
    pub income: bool,
    pub commodity: Uuid,
    /// Oldest first, through the next ones.
    pub dues: Vec<DueDate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DueDate {
    pub date: Date,
    /// Positive.
    pub expected: Decimal,
    /// The transaction that paid it.
    pub paid_by: Option<Uuid>,
}

/// A recurring expense or income a row may pay: what's due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    pub recurring: Uuid,
    pub date: Date,
    pub expected: Decimal,
}

/// What a row may pay: of `recurring` in its direction (and `commodity`, if
/// known), those with a due date it's for that nothing else paid: the last
/// one before it, or the next if that's nearer. `itself`: the row's own
/// transaction, if it's one.
#[must_use]
pub fn due(
    recurring: &[Recurring],
    commodity: Option<Uuid>,
    date: Date,
    amount: Decimal,
    itself: Option<Uuid>,
) -> Vec<Due> {
    recurring
        .iter()
        .filter(|r| r.income != amount.is_sign_negative())
        .filter(|r| commodity.is_none_or(|c| c == r.commodity))
        .filter_map(|r| {
            let after = r.dues.partition_point(|d| d.date <= date);
            let (before, next) = (after.checked_sub(1).map(|i| r.dues[i]), r.dues.get(after));
            let days = |d: &DueDate| (d.date - date).whole_days().abs();
            let open = |d: &DueDate| d.paid_by.is_none() || d.paid_by == itself;
            let next = next.copied().filter(|n| match before {
                Some(b) => days(n) < days(&b),
                // Before the first, by less than half the way to the second.
                None => r
                    .dues
                    .get(after + 1)
                    .is_none_or(|s| 2 * days(n) < (s.date - n.date).whole_days()),
            });
            let d = before.into_iter().chain(next).find(open)?;
            Some(Due {
                recurring: r.id,
                date: d.date,
                expected: d.expected,
            })
        })
        .collect()
}

impl History {
    /// The part of it dated before `date`.
    #[must_use]
    pub fn before(&self, date: Date) -> Self {
        Self {
            accounts: self.accounts.clone(),
            examples: self
                .examples
                .iter()
                .filter(|e| e.date < date)
                .cloned()
                .collect(),
            recurring: self.recurring.clone(),
            names: self.names.clone(),
            corrections: self.corrections.clone(),
        }
    }

    /// Identifies the data, for a suggester's identity: equal histories
    /// give equal snapshots.
    #[must_use]
    pub fn snapshot(&self) -> String {
        let mut examples: Vec<&Example> = self.examples.iter().collect();
        examples.sort_by_key(|e| e.transaction);
        let mut accounts: Vec<&Account> = self.accounts.iter().collect();
        accounts.sort_by_key(|a| a.id);
        let mut h = Sha256::new();
        let id = |v: Value| match v {
            Value::None => String::new(),
            Value::Id(u) => u.to_string(),
            Value::Account(u) => format!("a:{u}"),
        };
        for a in accounts {
            h.update(format!(
                "a|{}|{}|{}|{}|{}\n",
                a.id, a.kind, a.owner, a.liquid, a.archived
            ));
        }
        for e in examples {
            h.update(format!(
                "e|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
                e.transaction,
                e.account,
                e.date,
                e.amount.normalize(),
                e.text(),
                id(e.labels.counterparty),
                id(e.labels.category),
                id(e.labels.purpose),
                id(e.labels.recurring),
            ));
        }
        for r in &self.recurring {
            h.update(format!("r|{}|{}|{}\n", r.id, r.income, r.commodity));
            for d in &r.dues {
                h.update(format!("d|{}|{}\n", d.date, d.expected.normalize()));
            }
        }
        let mut names: Vec<&(Uuid, String)> = self.names.iter().collect();
        names.sort();
        for (id, name) in names {
            h.update(format!("n|{id}|{name}\n"));
        }
        h.finalize()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The latest date in it.
    #[must_use]
    pub fn through(&self) -> Option<Date> {
        self.examples.iter().map(|e| e.date).max()
    }

    /// The potential transfer matches of an example, as if the examples
    /// were staged rows: those in other accounts with the opposite amount,
    /// dated within [`TRANSFER_DAYS`]. The other side of a recorded transfer
    /// is one.
    #[must_use]
    pub fn transfer_candidates(&self, e: &Example) -> Vec<Candidate> {
        candidates(
            e.account,
            e.date,
            e.amount,
            self.examples.iter().map(|o| (o.account, o.date, o.amount)),
        )
    }

    /// What an example may pay, as if it were a staged row.
    #[must_use]
    pub fn due(&self, e: &Example) -> Vec<Due> {
        due(&self.recurring, None, e.date, e.amount, Some(e.transaction))
    }
}

/// The potential transfer matches of a row on `account`: the rows of
/// `others` (each `(account, date, amount)`) in another account, with the
/// opposite amount, dated within [`TRANSFER_DAYS`].
pub fn candidates(
    account: Uuid,
    date: Date,
    amount: Decimal,
    others: impl IntoIterator<Item = (Uuid, Date, Decimal)>,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = others
        .into_iter()
        .filter(|(a, d, x)| {
            *a != account && *x == -amount && (*d - date).whole_days().abs() <= TRANSFER_DAYS
        })
        .map(|(account, date, _)| Candidate { account, date })
        .collect();
    out.sort_by_key(|c| ((c.date - date).whole_days().abs(), c.account, c.date));
    out
}

/// A potential transfer match: a row in another of your accounts with the
/// opposite amount, dated within [`TRANSFER_DAYS`], that may be the other
/// side of the same transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub account: Uuid,
    pub date: Date,
}

/// A bank row to suggest labels for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The statement's account, when known.
    pub account: Option<Uuid>,
    pub date: Date,
    /// Signed: positive into the account.
    pub amount: Decimal,
    pub description: String,
    /// The bank's own text, if it came from a bank file.
    pub bank: Option<String>,
    /// What the bank file said about it, field by field (a JSON object), if
    /// it came from one.
    pub raw: serde_json::Value,
    pub facts: Facts,
    /// Its potential transfer matches, closest first.
    pub transfer_candidates: Vec<Candidate>,
    /// The recurring expenses or income it may pay.
    pub due: Vec<Due>,
    /// The existing transaction it duplicates, if any: never evidence for
    /// it, or every suggestion would echo the transaction it may replace.
    pub duplicates: Option<Uuid>,
}

impl Row {
    /// What's compared with past transactions' [`Example::text`].
    #[must_use]
    pub fn text(&self) -> &str {
        self.bank.as_deref().unwrap_or(&self.description)
    }
}

/// What kind of account a bank file says a statement is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    Bank,
    CreditCard,
}

impl StatementKind {
    /// Whether an account of this kind (`checking`, `credit_card`, …) fits.
    #[must_use]
    pub fn fits(self, account_kind: &str) -> bool {
        (account_kind == "credit_card") == (self == Self::CreditCard)
    }
}

/// A statement without an account, to suggest one for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// The bank file's name, if it was given.
    pub file_name: Option<String>,
    /// The last four of the account number the file names, if any (no
    /// account has it yet).
    pub number: Option<String>,
    pub kind: Option<StatementKind>,
    pub rows: Vec<Row>,
}

/// A suggested value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guess<T> {
    pub value: T,
    /// Per mille.
    pub confidence: u16,
    /// Short and readable: where it comes from.
    pub reason: String,
}

/// A suggester's proposal for one row: at most one guess per label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    pub counterparty: Option<Guess<Value>>,
    pub category: Option<Guess<Value>>,
    pub purpose: Option<Guess<Value>>,
    pub recurring: Option<Guess<Value>>,
}

impl Proposal {
    #[must_use]
    pub fn get(&self, label: Label) -> Option<&Guess<Value>> {
        match label {
            Label::Counterparty => self.counterparty.as_ref(),
            Label::Category => self.category.as_ref(),
            Label::Purpose => self.purpose.as_ref(),
            Label::Recurring => self.recurring.as_ref(),
        }
    }

    pub fn set(&mut self, label: Label, guess: Option<Guess<Value>>) {
        match label {
            Label::Counterparty => self.counterparty = guess,
            Label::Category => self.category = guess,
            Label::Purpose => self.purpose = guess,
            Label::Recurring => self.recurring = guess,
        }
    }
}

/// Anything that makes suggestions.
pub trait Suggester: Send + Sync {
    fn identity(&self) -> &Identity;

    /// One proposal per row, in order. Labels in a row's facts are left out.
    fn labels(&self, rows: &[Row]) -> Vec<Proposal>;

    /// The account a statement is for, if it can tell.
    fn account(&self, statement: &Statement) -> Option<Guess<Uuid>>;

    /// The labeled transactions most like a row (agreeing with its facts),
    /// most alike first, at most `n`: evidence a later level can be shown.
    /// None by default.
    fn similar(&self, _row: &Row, _n: usize) -> Vec<Uuid> {
        Vec::new()
    }

    /// For each label a row's facts leave open, the likeliest values, at most
    /// `n`, each with how likely it is, per mille, likeliest first: what a
    /// later level can choose among. Its guess alone, by default.
    fn likeliest(&self, row: &Row, _n: usize) -> Vec<(Label, Vec<(Value, u16)>)> {
        self.labels(std::slice::from_ref(row))
            .first()
            .into_iter()
            .flat_map(|p| Label::ALL.map(|l| (l, p.get(l))))
            .filter_map(|(l, g)| Some((l, vec![(g?.value, g?.confidence)])))
            .collect()
    }
}

/// A local method: learns from the ledger's history, in process.
pub trait Method: Send + Sync {
    /// E.g. `lexical-knn`.
    fn name(&self) -> &'static str;
    /// Changes whenever what it suggests from the same history may change.
    fn version(&self) -> &'static str;
    /// What takes long to learn from the history, and holds for a while as
    /// it grows: learned now and then, stored, and given to [`Self::train`].
    /// None if there's nothing of the kind, or too little history.
    fn learn(&self, _history: &History) -> Option<serde_json::Value> {
        None
    }

    /// Quick: done whenever the history changes. `learned`: from it or an
    /// earlier one, if there is any yet.
    fn train(&self, history: &History, learned: Option<&serde_json::Value>) -> Box<dyn Suggester>;

    /// How configuration names it: `<name>-v<version>`.
    fn id(&self) -> String {
        format!("{}-v{}", self.name(), self.version())
    }
}

#[cfg(test)]
mod tests;
