//! Compares versions of the suggestion stack on the ledger's own past: each,
//! built from everything before a period, suggests the period's transactions
//! as if they were being imported, and what it says is compared with the
//! ledger and with what the first one, the base, says of the same
//! transactions. What comes out is counts only.

use std::collections::BTreeMap;

use time::Date;
use uuid::Uuid;

use crate::{
    CONFIDENT, Example, Facts, Guess, History, Label, Row, Statement, StatementKind, Suggester,
    labeled, stack,
};

/// How many confidence bins: 0-99, 100-199, …, 900-1000 per mille.
pub const BINS: usize = 10;

/// What became of one question: whether the guess is right, and its
/// confidence, per mille; none without a guess.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outcome(Option<(bool, u16)>);

impl Outcome {
    fn of<T: PartialEq>(guess: Option<&Guess<T>>, truth: &T) -> Self {
        Self(guess.map(|g| (g.value == *truth, g.confidence)))
    }

    fn right(self) -> bool {
        self.0.is_some_and(|o| o.0)
    }

    /// Whether commit would take it.
    fn sure(self) -> bool {
        self.0.is_some_and(|o| o.1 >= CONFIDENT)
    }
}

/// What one version says of a period, in the same order whichever it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcomes {
    /// By transaction, the labels that apply to it.
    pub rows: Vec<Vec<(Label, Outcome)>>,
    /// Each account's transactions, as one statement asked its account.
    pub accounts: Vec<Outcome>,
}

/// Asks `levels`, built from what's before `start`, about `[start, end)`.
#[must_use]
pub fn outcomes(levels: &[&dyn Suggester], history: &History, start: Date, end: Date) -> Outcomes {
    let tests: Vec<&Example> = history
        .examples
        .iter()
        .filter(|e| e.date >= start && e.date < end)
        .collect();
    let rows: Vec<Row> = tests
        .iter()
        .map(|e| Row {
            account: Some(e.account),
            date: e.date,
            amount: e.amount,
            description: e.description.clone(),
            bank: e.bank.clone(),
            raw: e.raw.clone(),
            facts: Facts::default(),
            // As if each period's rows were staged together.
            transfer_candidates: history.transfer_candidates(e),
            due: history.due(e),
            duplicates: None,
        })
        .collect();
    let mut out = Outcomes::default();
    for ((e, r), p) in tests
        .iter()
        .zip(&rows)
        .zip(stack::labels(levels, &rows, &history.accounts))
    {
        // A transfer's other labels don't apply: not asked.
        let transfer = !labeled(
            &history.accounts,
            Some(e.account),
            e.amount,
            e.labels.counterparty,
        );
        let asked = Label::ALL.into_iter().filter(|l| {
            (!transfer || *l == Label::Counterparty)
                && (*l != Label::Recurring || !r.due.is_empty())
        });
        out.rows.push(
            asked
                .map(|l| {
                    let guess = p.get(l).map(|p| &p.guess);
                    (l, Outcome::of(guess, &e.labels.get(l)))
                })
                .collect(),
        );
    }

    let mut by_account: BTreeMap<Uuid, Vec<Row>> = BTreeMap::new();
    for (e, r) in tests.iter().zip(rows) {
        by_account.entry(e.account).or_default().push(Row {
            account: None,
            transfer_candidates: Vec::new(),
            due: Vec::new(),
            ..r
        });
    }
    for (account, rows) in by_account {
        let kind = history.accounts.iter().find(|a| a.id == account).map(|a| {
            if a.kind == "credit_card" {
                StatementKind::CreditCard
            } else {
                StatementKind::Bank
            }
        });
        let statement = Statement {
            file_name: None,
            number: None,
            kind,
            rows,
        };
        let pick = stack::account(levels, &statement);
        let guess = pick.as_ref().map(|p| &p.guess);
        out.accounts.push(Outcome::of(guess, &account));
    }
    out
}

/// One label's outcomes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub asked: u32,
    pub right: u32,
    /// Confident, so that commit would take it.
    pub sure: u32,
    pub sure_right: u32,
    /// Right where the base isn't.
    pub gained: u32,
    /// Not right where the base is.
    pub lost: u32,
}

impl Counts {
    fn add(&mut self, base: Outcome, this: Outcome) {
        let (was, is) = (base.right(), this.right());
        self.asked += 1;
        self.right += u32::from(is);
        self.sure += u32::from(this.sure());
        self.sure_right += u32::from(this.sure() && is);
        self.gained += u32::from(is && !was);
        self.lost += u32::from(was && !is);
    }
}

/// A version's outcomes next to the base's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub labels: BTreeMap<Label, Counts>,
    /// Statements' accounts.
    pub accounts: Counts,
    pub transactions: u32,
    /// Transactions with every label right; with every label sure; both.
    pub all_right: u32,
    pub all_sure: u32,
    pub all_sure_right: u32,
    /// Labels' guesses by confidence, `(guesses, right)`.
    pub bins: [(u32, u32); BINS],
}

impl Tally {
    /// Adds a period.
    pub fn add(&mut self, base: &Outcomes, this: &Outcomes) {
        for (was, is) in base.rows.iter().zip(&this.rows) {
            for ((l, was), (_, is)) in was.iter().zip(is) {
                self.labels.entry(*l).or_default().add(*was, *is);
                if let Some((right, confidence)) = is.0 {
                    let bin = &mut self.bins[usize::from(confidence / 100).min(BINS - 1)];
                    bin.0 += 1;
                    bin.1 += u32::from(right);
                }
            }
            let right = is.iter().all(|o| o.1.right());
            let sure = is.iter().all(|o| o.1.sure());
            self.transactions += 1;
            self.all_right += u32::from(right);
            self.all_sure += u32::from(sure);
            self.all_sure_right += u32::from(right && sure);
        }
        for (was, is) in base.accounts.iter().zip(&this.accounts) {
            self.accounts.add(*was, *is);
        }
    }
}

#[cfg(test)]
mod tests;
