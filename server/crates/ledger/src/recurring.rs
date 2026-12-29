//! What's expected again and again: when it's due, which payment paid each
//! due date, how much was expected, and what became of it. Worked out from
//! the payments whenever it's asked; nothing of it is stored.

use time::{Date, Duration, Month as CalendarMonth};

use crate::amount::Amount;

/// How long after a due date its payment can still be on its way to the
/// account's records.
pub const GRACE_DAYS: i64 = 5;
/// This many late in a row, with nothing paid since: it looks ended.
const ENDED_AFTER: usize = 2;
/// How much worse paying a day early is than a day late, when deciding which
/// due date a payment was for.
const EARLY: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Day,
    Week,
    Month,
    Year,
}

/// When it's due: `first`, then every so many units, through `ends`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub first: Date,
    pub every: u16,
    pub unit: Unit,
    pub ends: Option<Date>,
}

impl Schedule {
    /// The `n`th due date, counted from the first. One on the 31st is due
    /// on the last day of shorter months.
    /// Before the first, `n` is negative.
    #[must_use]
    pub fn nth(&self, n: i32) -> Option<Date> {
        let steps = i64::from(n) * i64::from(self.every.max(1));
        let months = match self.unit {
            Unit::Day => return self.first.checked_add(Duration::days(steps)),
            Unit::Week => return self.first.checked_add(Duration::days(steps * 7)),
            Unit::Month => steps,
            Unit::Year => steps * 12,
        };
        let from = i64::from(self.first.year()) * 12 + i64::from(u8::from(self.first.month())) - 1;
        let to = from + months;
        let year = i32::try_from(to.div_euclid(12)).ok()?;
        let month = CalendarMonth::try_from(u8::try_from(to.rem_euclid(12) + 1).ok()?).ok()?;
        let day = self.first.day().min(month.length(year));
        Date::from_calendar_date(year, month, day).ok()
    }

    /// Every due date through `through`.
    #[must_use]
    pub fn dues(&self, through: Date) -> Vec<Date> {
        let last = self.ends.map_or(through, |e| e.min(through));
        (0..)
            .map_while(|n| self.nth(n))
            .take_while(|d| *d <= last)
            .collect()
    }

    /// The first due date on or after `day`.
    #[must_use]
    pub fn next(&self, day: Date) -> Option<Date> {
        (0..)
            .map_while(|n| self.nth(n))
            .find(|d| *d >= day)
            .filter(|d| self.ends.is_none_or(|e| *d <= e))
    }

    /// About how many days apart it's due.
    #[must_use]
    pub fn days(&self) -> i64 {
        i64::from(self.every.max(1))
            * match self.unit {
                Unit::Day => 1,
                Unit::Week => 7,
                Unit::Month => 30,
                Unit::Year => 365,
            }
    }

    /// Whether a payment on `paid` can be for the due date `due`: at most
    /// an interval late, or half of one early.
    fn reaches(&self, due: Date, paid: Date) -> bool {
        let late = (paid - due).whole_days();
        late <= self.days() && -late <= self.days() / 2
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
    /// What was last paid by then, or set.
    pub expected: Amount,
    pub status: Status,
    /// Which payment paid it.
    pub payment: Option<usize>,
}

/// What's expected on `due`: what was `last` paid, or the amount set since,
/// of those `set` by hand (from when each is, oldest first). `None` if there
/// was neither yet.
#[must_use]
pub fn expected<T: Copy>(set: &[(Date, T)], last: Option<(Date, T)>, due: Date) -> Option<T> {
    let set = set.iter().rev().find(|(from, _)| *from <= due).copied();
    match (last, set) {
        (Some(paid), Some(set)) => Some(if paid.0 >= set.0 { paid.1 } else { set.1 }),
        (paid, set) => paid.or(set).map(|(_, amount)| amount),
    }
}

/// What it is and what's known of it.
#[derive(Debug, Clone, Copy)]
pub struct Expectation<'a> {
    pub schedule: Schedule,
    /// The amounts set by hand, and from when each is expected: at least one,
    /// oldest first.
    pub amounts: &'a [(Date, Amount)],
    /// Sorted by date.
    pub payments: &'a [Payment],
    /// The last day the records of the account it's paid from reach.
    pub known_to: Option<Date>,
}

impl Expectation<'_> {
    /// Every due date through `through`.
    #[must_use]
    pub fn dues(&self, today: Date, through: Date) -> Vec<Due> {
        let last = self.payments.last().map_or(through, |p| {
            // A payment can be for a due date after it.
            through.max(p.date + Duration::days(self.schedule.days()))
        });
        let dates = self.schedule.dues(last);
        let paid: Vec<Date> = self.payments.iter().map(|p| p.date).collect();
        let mut by_due = vec![None; dates.len()];
        for (payment, due) in align(&self.schedule, &dates, &paid).into_iter().enumerate() {
            if let Some(d) = due {
                by_due[d] = Some(payment);
            }
        }
        let last_paid = by_due.iter().rposition(Option::is_some);
        let mut latest: Option<(Date, Amount)> = None;
        let mut out = Vec::with_capacity(dates.len());
        for (i, date) in dates.into_iter().enumerate() {
            let expected = expected(self.amounts, latest, date)
                // Before there was anything to expect.
                .or_else(|| by_due[i].map(|p| self.payments[p].amount))
                .or_else(|| self.amounts.first().map(|(_, a)| *a))
                .unwrap_or_default();
            let status = if by_due[i].is_some() {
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
            if let Some(p) = by_due[i] {
                latest = Some((date, self.payments[p].amount));
            }
            if date <= through || by_due[i].is_some() {
                out.push(Due {
                    date,
                    expected,
                    status,
                    payment: by_due[i],
                });
            }
        }
        out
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
                    .is_some_and(|d| schedule.nth_after(d.date).is_none()))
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
    fn nth_after(&self, day: Date) -> Option<Date> {
        self.next(day.next_day()?)
    }
}

#[cfg(test)]
mod tests;
