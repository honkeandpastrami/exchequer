//! The levels together: tried in order (local AI, remote
//! AI). A level runs while anything is still below [`CONFIDENT`];
//! labels already settled, by you or confidently by an earlier level, are
//! given to the next level as facts. A label nobody is confident about keeps
//! the most confident guess any level made. Once a row's other side is
//! settled as one of your accounts, a transfer, its category and purpose
//! don't apply and it pays nothing recurring: they're settled as none. So is
//! recurring when the row can't pay anything that is.

use uuid::Uuid;

use crate::{
    Account, CONFIDENT, Facts, Guess, Label, Proposal, Row, Statement, Suggester, Value, labeled,
};

/// A guess and the level (its index in the stack) that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick<T> {
    pub level: usize,
    pub guess: Guess<T>,
}

/// A row's picks, one per label at most.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub counterparty: Option<Pick<Value>>,
    pub category: Option<Pick<Value>>,
    pub purpose: Option<Pick<Value>>,
    pub recurring: Option<Pick<Value>>,
    /// The answers a surer one was picked over.
    pub others: Vec<(Label, Pick<Value>)>,
}

impl Picks {
    #[must_use]
    pub fn get(&self, label: Label) -> Option<&Pick<Value>> {
        match label {
            Label::Counterparty => self.counterparty.as_ref(),
            Label::Category => self.category.as_ref(),
            Label::Purpose => self.purpose.as_ref(),
            Label::Recurring => self.recurring.as_ref(),
        }
    }

    fn slot(&mut self, label: Label) -> &mut Option<Pick<Value>> {
        match label {
            Label::Counterparty => &mut self.counterparty,
            Label::Category => &mut self.category,
            Label::Purpose => &mut self.purpose,
            Label::Recurring => &mut self.recurring,
        }
    }
}

/// What's settled for a row: its facts, the confident picks so far, and a
/// transfer's category and purpose, and recurring with nothing due, as none.
fn settled(r: &Row, picks: &Picks, accounts: &[Account]) -> Facts {
    let mut facts = r.facts;
    if r.due.is_empty() && facts.recurring.is_none() {
        facts.recurring = Some(Value::None);
    }
    for l in Label::ALL {
        if let Some(p) = picks.get(l)
            && facts.get(l).is_none()
            && p.guess.confidence >= CONFIDENT
        {
            facts.set(l, p.guess.value);
        }
    }
    if let Some(other) = facts.counterparty
        && !labeled(accounts, r.account, r.amount, other)
    {
        for l in [Label::Category, Label::Purpose, Label::Recurring] {
            if facts.get(l).is_none() {
                facts.set(l, Value::None);
            }
        }
    }
    facts
}

/// The rows with something still short of confident, each by its index and
/// with everything that's settled as facts: what the next level is asked.
#[must_use]
pub fn open(rows: &[Row], picks: &[Picks], accounts: &[Account]) -> Vec<(usize, Row)> {
    rows.iter()
        .zip(picks)
        .enumerate()
        .filter_map(|(i, (r, p))| {
            let facts = settled(r, p, accounts);
            (!facts.all_settled()).then(|| (i, Row { facts, ..r.clone() }))
        })
        .collect()
}

/// Takes a level's proposal for a row it was asked about ([`open`]), where
/// it's surer than what was picked before.
pub fn take(picks: &mut Picks, level: usize, asked: &Row, proposal: &Proposal) {
    for l in Label::ALL {
        if asked.facts.get(l).is_some() {
            continue;
        }
        let Some(g) = proposal.get(l) else { continue };
        let pick = Pick {
            level,
            guess: g.clone(),
        };
        let slot = picks.slot(l);
        let other = match slot {
            Some(old) if pick.guess.confidence <= old.guess.confidence => Some(pick),
            _ => slot.replace(pick),
        };
        picks.others.extend(other.map(|o| (l, o)));
    }
}

/// Once every level answered: a transfer settled late loses its other
/// guesses.
pub fn finish(row: &Row, picks: &mut Picks, accounts: &[Account]) {
    let other = row.facts.counterparty.or_else(|| {
        picks
            .counterparty
            .as_ref()
            .filter(|c| c.guess.confidence >= CONFIDENT)
            .map(|c| c.guess.value)
    });
    if other.is_some_and(|v| !labeled(accounts, row.account, row.amount, v)) {
        for l in [Label::Category, Label::Purpose, Label::Recurring] {
            *picks.slot(l) = None;
            picks.others.retain(|o| o.0 != l);
        }
    }
}

/// Labels for each row, in order. A row's own facts are never suggested.
/// `accounts` are yours, to tell a transfer from an expense or income
/// between a liquid and a non-liquid account.
#[must_use]
pub fn labels(levels: &[&dyn Suggester], rows: &[Row], accounts: &[Account]) -> Vec<Picks> {
    let mut out: Vec<Picks> = vec![Picks::default(); rows.len()];
    for (level, s) in levels.iter().enumerate() {
        let (which, asked): (Vec<usize>, Vec<Row>) = open(rows, &out, accounts).into_iter().unzip();
        if asked.is_empty() {
            break;
        }
        for ((i, row), p) in which.into_iter().zip(&asked).zip(s.labels(&asked)) {
            take(&mut out[i], level, row, &p);
        }
    }
    for (r, p) in rows.iter().zip(&mut out) {
        finish(r, p, accounts);
    }
    out
}

/// A statement's account.
#[must_use]
pub fn account(levels: &[&dyn Suggester], statement: &Statement) -> Option<Pick<Uuid>> {
    let mut best: Option<Pick<Uuid>> = None;
    for (level, s) in levels.iter().enumerate() {
        if best
            .as_ref()
            .is_some_and(|b| b.guess.confidence >= CONFIDENT)
        {
            break;
        }
        if let Some(g) = s.account(statement)
            && best
                .as_ref()
                .is_none_or(|b| g.confidence > b.guess.confidence)
        {
            best = Some(Pick { level, guess: g });
        }
    }
    best
}

/// Facts from the labels you chose: `chosen` names them, `values` holds
/// what each is set to.
#[must_use]
pub fn facts(chosen: &[Label], values: &crate::Labels) -> Facts {
    let mut f = Facts::default();
    for l in chosen {
        f.set(*l, values.get(*l));
    }
    f
}

#[cfg(test)]
mod tests;
