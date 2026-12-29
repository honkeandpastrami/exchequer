//! What's expected again and again: when it's due, which payment paid each
//! due date, how much was expected, and what became of it. Worked out from
//! the payments whenever it's asked; nothing of it is stored.

mod rule;

use time::{Date, Duration};

use crate::amount::Amount;
pub use rule::{Rule, RuleError};

/// How long after a due date its payment can still be on its way to the
/// account's records.
pub const GRACE_DAYS: i64 = 5;
/// This many late in a row, with nothing paid since: it looks ended.
const ENDED_AFTER: usize = 2;
/// How much worse paying a day early is than a day late, when deciding which
/// due date a payment was for.
const EARLY: i64 = 3;

/// When it's due: as its rule says, from `first` through `ends`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    first: Date,
    rule: Rule,
    ends: Option<Date>,
    /// About how many days apart it's due.
    days: i64,
}

/// How many due dates tell how far apart they are.
const SAMPLE: usize = 13;

impl Schedule {
    #[must_use]
    pub fn new(first: Date, rule: Rule, ends: Option<Date>) -> Self {
        let sample: Vec<Date> = rule.dates(first).take(SAMPLE).collect();
        let days = match (sample.first(), sample.last()) {
            (Some(from), Some(to)) if from < to => {
                let steps = i64::try_from(sample.len()).unwrap_or(1) - 1;
                ((*to - *from).whole_days() + steps / 2) / steps
            }
            _ => 1,
        };
        Self {
            first,
            rule,
            ends,
            days: days.max(1),
        }
    }

    /// Every due date through `through`.
    #[must_use]
    pub fn dues(&self, through: Date) -> Vec<Date> {
        let last = self.ends.map_or(through, |e| e.min(through));
        self.rule
            .dates(self.first)
            .take_while(|d| *d <= last)
            .collect()
    }

    /// The first due date on or after `day`.
    #[must_use]
    pub fn next(&self, day: Date) -> Option<Date> {
        self.rule
            .dates(self.first)
            .find(|d| *d >= day)
            .filter(|d| self.ends.is_none_or(|e| *d <= e))
    }

    /// About how many days apart it's due.
    #[must_use]
    pub const fn days(&self) -> i64 {
        self.days
    }

    /// Whether a payment on `paid` can be for the due date `due`: at most
    /// an interval late, or half of one early.
    fn reaches(&self, due: Date, paid: Date) -> bool {
        let late = (paid - due).whole_days();
        late <= self.days && -late <= self.days / 2
    }
}

/// How far a payment is from a due date, when choosing.
fn distance(due: Date, paid: Date) -> i64 {
    let late = (paid - due).whole_days();
    if late < 0 { -late * EARLY } else { late }
}

/// Which due date each payment was for: in order, at most one each, as many
/// as can be, and the closest overall. Both lists are sorted; the answer has
/// one index into `dues` per payment, `None` for one too many.
#[must_use]
pub fn align(schedule: &Schedule, dues: &[Date], paid: &[Date]) -> Vec<Option<usize>> {
    // Worse than any distance a payment can be from its due date.
    let extra = schedule.days() * (EARLY + 1) + 1;
    let (n, m) = (paid.len(), dues.len());
    // best[i][j]: the least cost of the first i payments on the first j dues.
    let mut best = vec![vec![0_i64; m + 1]; n + 1];
    for i in 1..=n {
        best[i][0] = best[i - 1][0] + extra;
        for j in 1..=m {
            let mut cost = best[i][j - 1].min(best[i - 1][j] + extra);
            if schedule.reaches(dues[j - 1], paid[i - 1]) {
                cost = cost.min(best[i - 1][j - 1] + distance(dues[j - 1], paid[i - 1]));
            }
            best[i][j] = cost;
        }
    }
    let mut out = vec![None; n];
    let (mut i, mut j) = (n, m);
    while i > 0 {
        if j > 0
            && schedule.reaches(dues[j - 1], paid[i - 1])
            && best[i][j] == best[i - 1][j - 1] + distance(dues[j - 1], paid[i - 1])
        {
            (i, j) = (i - 1, j - 1);
            out[i] = Some(j);
        } else if j > 0 && best[i][j] == best[i][j - 1] {
            j -= 1;
        } else {
            i -= 1;
        }
    }
    out
}

/// One transaction's splits that pay it, added up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Payment {
    pub date: Date,
    pub amount: Amount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Paid,
    /// Due today or later.
    Upcoming,
    /// Due before today, but the account's records don't reach that far.
    Unknown,
    /// Not paid, and the account's records go past it.
    Late,
    /// Not paid, and a later one was.
    Skipped,
}

/// One due date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    pub date: Date,
    pub expected: Amount,
    pub status: Status,
    /// Which payment paid it.
    pub payment: Option<usize>,
}

/// What's expected from a day on, until the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expected {
    pub from: Date,
    pub amount: Amount,
    /// The price a payment for the due date `from` changed it to: expected
    /// on the ones after it.
    pub paid: bool,
}

/// What's expected on `due`, of `amounts`, oldest first.
fn expected(amounts: &[Expected], due: Date) -> Option<Amount> {
    let on = |a: &&Expected| a.from < due || (a.from == due && !a.paid);
    amounts.iter().rev().find(on).map(|a| a.amount)
}

/// What it is and what's known of it.
#[derive(Debug, Clone, Copy)]
pub struct Expectation<'a> {
    pub schedule: &'a Schedule,
    /// The amounts written down, oldest first.
    pub amounts: &'a [Expected],
    /// The last due date whose payment they already count.
    pub counted: Option<Date>,
    /// Sorted by date.
    pub payments: &'a [Payment],
    /// The last day the records of the account it's paid from reach.
    pub known_to: Option<Date>,
}

impl Expectation<'_> {
    /// The due dates through `through`, or the last one paid if that's
    /// later, and which payment paid each.
    fn paid(&self, through: Date) -> Vec<(Date, Option<usize>)> {
        let last = self.payments.last().map_or(through, |p| {
            // A payment can be for a due date after it.
            through.max(p.date + Duration::days(self.schedule.days()))
        });
        let dates = self.schedule.dues(last);
        let paid: Vec<Date> = self.payments.iter().map(|p| p.date).collect();
        let mut out: Vec<(Date, Option<usize>)> = dates.iter().map(|d| (*d, None)).collect();
        for (payment, due) in align(self.schedule, &dates, &paid).into_iter().enumerate() {
            if let Some(d) = due {
                out[d].1 = Some(payment);
            }
        }
        out.retain(|(d, p)| *d <= through || p.is_some());
        out
    }

    /// What's expected and from when, oldest first: the amounts written
    /// down, and each new price paid since.
    #[must_use]
    pub fn amounts(&self) -> Vec<Expected> {
        let mut out = self.with_paid(&self.paid(self.schedule.first));
        out.dedup_by_key(|a| a.amount);
        out
    }

    /// The last due date paid, once it is.
    #[must_use]
    pub fn last_paid(&self) -> Option<Date> {
        let dues = self.paid(self.schedule.first);
        dues.iter().rev().find(|d| d.1.is_some()).map(|d| d.0)
    }

    fn with_paid(&self, dues: &[(Date, Option<usize>)]) -> Vec<Expected> {
        let mut out = self.amounts.to_vec();
        for (due, payment) in dues {
            let Some(p) = payment.filter(|_| self.counted.is_none_or(|c| *due > c)) else {
                continue;
            };
            let amount = self.payments[p].amount;
            let at = out.partition_point(|a| a.from <= *due);
            if out[..at].last().is_none_or(|a| a.amount != amount) {
                out.insert(
                    at,
                    Expected {
                        from: *due,
                        amount,
                        paid: true,
                    },
                );
            }
        }
        out
    }

    /// Every due date through `through`.
    #[must_use]
    pub fn dues(&self, today: Date, through: Date) -> Vec<Due> {
        let dates = self.paid(through);
        let amounts = self.with_paid(&dates);
        let last_paid = dates.iter().rposition(|d| d.1.is_some());
        dates
            .into_iter()
            .enumerate()
            .map(|(i, (date, payment))| {
                let status = if payment.is_some() {
                    Status::Paid
                } else if last_paid.is_some_and(|l| l > i) {
                    Status::Skipped
                } else if date >= today {
                    Status::Upcoming
                } else if self
                    .known_to
                    .is_some_and(|k| k > date + Duration::days(GRACE_DAYS))
                {
                    Status::Late
                } else {
                    Status::Unknown
                };
                Due {
                    date,
                    expected: expected(&amounts, date)
                        // Before there was anything to expect.
                        .or_else(|| payment.map(|p| self.payments[p].amount))
                        .or_else(|| amounts.first().map(|a| a.amount))
                        .unwrap_or_default(),
                    status,
                    payment,
                }
            })
            .collect()
    }
}

/// Where it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Nothing is late.
    Current,
    Late,
    /// Several in a row weren't paid.
    LooksEnded,
    /// Its last due date has passed, or was paid.
    Ended,
}

/// Where it stands, from its due dates so far ([`Expectation::dues`]).
#[must_use]
pub fn standing(schedule: &Schedule, dues: &[Due], today: Date) -> Standing {
    let late = dues.iter().filter(|d| d.status == Status::Late).count();
    let open = dues
        .iter()
        .any(|d| matches!(d.status, Status::Upcoming | Status::Unknown));
    let over = schedule.ends.is_some_and(|e| {
        e < today
            || (!open
                && dues
                    .last()
                    .is_some_and(|d| schedule.next_after(d.date).is_none()))
    });
    if late >= ENDED_AFTER && !over {
        Standing::LooksEnded
    } else if late > 0 {
        Standing::Late
    } else if over && !open {
        Standing::Ended
    } else {
        Standing::Current
    }
}

impl Schedule {
    /// The due date after `day`.
    fn next_after(&self, day: Date) -> Option<Date> {
        self.next(day.next_day()?)
    }
}

/// How something seems to repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub rule: Rule,
    pub first: Date,
    /// Which payments follow it.
    pub payments: Vec<usize>,
}

/// The rules things usually have, the likeliest first.
const USUAL: [&str; 8] = [
    "FREQ=MONTHLY",
    "FREQ=WEEKLY",
    "FREQ=WEEKLY;INTERVAL=2",
    "FREQ=WEEKLY;INTERVAL=4",
    "FREQ=MONTHLY;INTERVAL=3",
    "FREQ=MONTHLY;INTERVAL=6",
    "FREQ=MONTHLY;INTERVAL=2",
    "FREQ=YEARLY",
];

/// Whether one payment can follow another of the same thing: a price
/// changes, but not to more than twice as much, nor less than half.
fn alike(a: Amount, b: Amount) -> bool {
    let (a, b) = (a.as_decimal(), b.as_decimal());
    a <= b + b && b <= a + a
}

/// Which of `payments` (sorted by date) paid `schedule`'s due dates through
/// `through`, going back from the last, which was about `amount`: at most one
/// each, and each about as much as the one after it.
#[must_use]
pub fn follow(
    schedule: &Schedule,
    amount: Amount,
    payments: &[Payment],
    through: Date,
) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut last = amount;
    for due in schedule.dues(through).into_iter().rev() {
        let near = payments.iter().enumerate().filter(|(i, p)| {
            // In time for this one: nearer it than the one before or after.
            2 * (p.date - due).whole_days().abs() < schedule.days()
                && out.last().is_none_or(|o| i < o)
                && alike(p.amount, last)
        });
        let apart = |p: &Payment| {
            let by = p.amount.as_decimal() - last.as_decimal();
            (by.abs(), (p.date - due).whole_days().abs())
        };
        if let Some((i, p)) = near.min_by_key(|(_, p)| apart(p)) {
            out.push(i);
            last = p.amount;
        }
    }
    out.reverse();
    out
}

/// How `payments[seed]` repeats, going by the others, all sorted by date and
/// maybe of the same thing. Monthly from its date, if nothing says.
#[must_use]
pub fn pattern(seed: usize, payments: &[Payment]) -> Pattern {
    let p = payments[seed];
    let last = payments.last().map_or(p.date, |l| l.date);
    let mut best: Option<(i64, Pattern)> = None;
    for rule in USUAL.iter().filter_map(|r| r.parse::<Rule>().ok()) {
        // From each earlier payment that leads to this one.
        for first in payments[..=seed].iter().map(|f| f.date) {
            let schedule = Schedule::new(first, rule.clone(), None);
            let half = Duration::days(schedule.days() / 2);
            let found = follow(&schedule, p.amount, payments, last + half);
            if found.len() < 2 || !found.contains(&seed) {
                continue;
            }
            let dues = schedule.dues(payments[found[found.len() - 1]].date + half);
            let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
            let off: i64 = found
                .iter()
                .filter_map(|i| {
                    let day = payments[*i].date;
                    dues.iter().map(|d| (day - *d).whole_days().abs()).min()
                })
                .sum();
            // Most paid, fewest missed, closest to their days.
            let missed = count(dues.len().max(found.len()) - found.len());
            let score = 100 * count(found.len()) - 150 * missed - 100 * off / schedule.days();
            if best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((
                    score,
                    Pattern {
                        rule: rule.clone(),
                        first,
                        payments: found,
                    },
                ));
            }
        }
    }
    best.map_or_else(
        || Pattern {
            rule: Rule::monthly(),
            first: p.date,
            payments: vec![seed],
        },
        |b| b.1,
    )
}

#[cfg(test)]
mod tests;
