//! `recurring-match`: which recurring expense or income a payment is, from
//! those due around its date and not paid yet; which past payments a new one
//! has; and how often something repeats.
//!
//! A payment is compared with what's expected: the counterparty and the
//! text against past payments', the amount against the last one, the date
//! against the due date, the account. Calibrated on the matches there
//! already are, as every local suggestion.

use std::collections::HashSet;

use ledger::recurring::{Schedule, Unit, align, expected};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use suggest::{CERTAIN, Guess, Identity, Kind, Value};
use time::{Date, Duration};
use uuid::Uuid;

use crate::calibrate::Curve;
use crate::normalize;
use crate::params::{
    CALIBRATION, CALIBRATION_MATCHES, NEAR_AMOUNT, NEARBY, ONLY_AMOUNT, RECENT, UNCALIBRATED_MATCH,
    WINDOW_DAYS, WORTH_ASKING,
};

/// A payment, matched or to match: an income or expense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paid {
    pub date: Date,
    /// Positive.
    pub amount: Decimal,
    pub description: String,
    pub account: Option<Uuid>,
    pub commodity: Uuid,
    pub income: bool,
    /// The other side, if it's settled.
    pub side: Option<Value>,
}

/// A recurring expense or income and what paid it so far, by date.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: Uuid,
    pub name: String,
    pub income: bool,
    pub commodity: Uuid,
    pub schedule: Schedule,
    /// The amounts set by hand, and from when, oldest first.
    pub amounts: Vec<(Date, Decimal)>,
    /// `None`: not said.
    pub counterparty: Option<Uuid>,
    pub category: Option<Uuid>,
    pub purpose: Option<Uuid>,
    /// Its counterparty's name.
    pub counterparty_name: Option<String>,
    pub payments: Vec<Paid>,
}

/// A due date a payment could be for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub due: Date,
    pub expected: Decimal,
}

/// A guess at what a payment is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub item: Uuid,
    pub due: Date,
    pub guess: Guess<Uuid>,
}

/// A payment's possible items, best first, and which of them a later level
/// could be asked about.
#[derive(Debug, Clone, Default)]
pub struct Matches {
    pub best: Option<Match>,
    pub worth_asking: Vec<(Uuid, Open)>,
}

/// How many days from a due date its payment can be: up to half an interval
/// for a short one, a third for the others.
fn window(s: &Schedule) -> i64 {
    let days = s.days();
    let part = if days <= 14 { days / 2 } else { days / 3 };
    part.clamp(1, WINDOW_DAYS)
}

/// An item, with what's looked up of it again and again.
struct Known {
    item: Item,
    /// Its due dates, for as long as payments are known and a while more.
    dues: Vec<Date>,
    /// Each payment's normalized text.
    keys: Vec<String>,
    /// Its name's, and its counterparty's.
    names: Vec<String>,
}

impl Known {
    fn new(item: Item, horizon: Date) -> Self {
        Self {
            dues: item.schedule.dues(horizon),
            keys: item
                .payments
                .iter()
                .map(|p| normalize::key(&p.description))
                .collect(),
            names: names(&item),
            item,
        }
    }

    /// The due dates near `date` the first `n` payments didn't pay.
    fn open(&self, n: usize, date: Date) -> Vec<Open> {
        let i = &self.item;
        let window = window(&i.schedule);
        // Which payment is for which due date depends only on those around.
        let from = date - Duration::days(NEARBY * i.schedule.days());
        let through = date + Duration::days(window);
        let further;
        let dues = if self.dues.last().is_none_or(|d| *d < through) {
            further = i.schedule.dues(through);
            &further
        } else {
            &self.dues
        };
        let dues =
            &dues[dues.partition_point(|d| *d < from)..dues.partition_point(|d| *d <= through)];
        let payments = &i.payments[..n];
        let near: Vec<Date> = payments[payments.partition_point(|p| p.date < from)..]
            .iter()
            .map(|p| p.date)
            .collect();
        let paid = paid(&i.schedule, dues, &near);
        dues.iter()
            .enumerate()
            .filter(|(k, d)| !paid.contains(k) && (**d - date).whole_days().abs() <= window)
            .map(|(_, due)| {
                let last = payments[..payments.partition_point(|p| p.date < *due)].last();
                Open {
                    due: *due,
                    expected: expected(&i.amounts, last.map(|l| (l.date, l.amount)), *due)
                        .or_else(|| i.amounts.first().map(|(_, a)| *a))
                        .unwrap_or_default(),
                }
            })
            .collect()
    }

    /// How much `p` (its normalized text `key`) looks like its payment for
    /// `open`, 0 to 1, going by the first `n` payments.
    fn score(&self, n: usize, p: &Paid, key: &str, open: &Open) -> f32 {
        let i = &self.item;
        let recent = &i.payments[n.saturating_sub(RECENT)..n];
        let texts: HashSet<&String> = self.keys[n.saturating_sub(RECENT)..n].iter().collect();
        let text = texts
            .into_iter()
            .map(|t| likeness(key, t))
            .chain(self.names.iter().map(|t| 0.9 * likeness(key, t)))
            .fold(0.0_f32, f32::max);
        let same_side = match (p.side, i.counterparty) {
            (Some(Value::Id(a)), Some(b)) => Some(a == b),
            (Some(Value::Account(_)), Some(_)) => Some(false),
            _ => None,
        };
        let who = match same_side {
            Some(true) => text.max(0.95),
            // Someone else is who it was paid to.
            Some(false) => text * 0.4,
            None => text,
        };
        let off = apart(p.amount, open.expected);
        // One whose amount always moves can move again.
        let moves = recent
            .windows(2)
            .map(|w| apart(w[0].amount, w[1].amount))
            .fold(0.0_f32, f32::max)
            .min(0.5);
        let amount = (-off / (0.2 + 2.0 * moves)).exp();
        let days = (p.date - open.due).whole_days().abs() as f32;
        let when = 1.0 - 0.4 * days / window(&i.schedule) as f32;
        let account = match (p.account, recent.last().and_then(|q| q.account)) {
            (Some(a), Some(b)) if a != b => 0.85,
            _ => 1.0,
        };
        who * (0.3 + 0.7 * amount) * when * account
    }
}

/// An item's name and its counterparty's, normalized.
fn names(item: &Item) -> Vec<String> {
    [Some(&item.name), item.counterparty_name.as_ref()]
        .into_iter()
        .flatten()
        .map(|n| normalize::key(n))
        .collect()
}

/// Which due dates were paid, by index.
fn paid(schedule: &Schedule, dues: &[Date], payments: &[Date]) -> HashSet<usize> {
    align(schedule, dues, payments)
        .into_iter()
        .flatten()
        .collect()
}

/// How different two amounts are, as a share of the bigger.
fn apart(a: Decimal, b: Decimal) -> f32 {
    let most = a.max(b);
    if most.is_zero() {
        return 0.0;
    }
    ((a - b).abs() / most).to_f32().unwrap_or(1.0)
}

/// How alike two normalized texts are: the share of their words in both.
fn likeness(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let words = |s: &str| -> HashSet<String> { s.split(' ').map(str::to_owned).collect() };
    let (a, b) = (words(a), words(b));
    let both = a.intersection(&b).count() as f32;
    // A short text inside a long one is the same name with more said.
    both / (a.len().min(b.len()) as f32 * 0.6 + a.len().max(b.len()) as f32 * 0.4)
}

/// The matcher, for the items and payments there are now.
pub struct Matcher {
    items: Vec<Known>,
    curve: Option<Curve>,
    identity: Identity,
}

impl Matcher {
    /// `others`: payments that are for none of `items`.
    #[must_use]
    pub fn train(items: Vec<Item>, others: &[Paid]) -> Self {
        let matched: usize = items.iter().map(|i| i.payments.len()).sum();
        let through = items
            .iter()
            .filter_map(|i| i.payments.last().map(|p| p.date))
            .max();
        let identity = Identity {
            kind: Kind::Local,
            name: "recurring-match".to_owned(),
            version: "1".to_owned(),
            details: serde_json::json!({
                "items": items.len(),
                "matches": matched,
                "through": through.map(|d| d.to_string()),
            }),
        };
        let latest = items.iter().flat_map(|i| &i.payments).chain(others);
        let horizon = latest
            .map(|p| p.date)
            .max()
            .map_or(Date::MIN, |d| d + Duration::days(400));
        let mut out = Self {
            items: items.into_iter().map(|i| Known::new(i, horizon)).collect(),
            curve: None,
            identity,
        };
        if matched >= CALIBRATION_MATCHES {
            out.curve = Some(out.calibrate(others));
        }
        out
    }

    #[must_use]
    pub const fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Its own guesses on past payments, from what was known before each.
    fn calibrate(&self, others: &[Paid]) -> Curve {
        let matched = self
            .items
            .iter()
            .flat_map(|i| i.item.payments.iter().map(move |p| (p, Some(i.item.id))));
        let all = matched.chain(others.iter().map(|p| (p, None)));
        let since = all
            .clone()
            .map(|(p, _)| p.date)
            .max()
            .map_or(Date::MIN, |d| d - CALIBRATION);
        let points = all
            .filter(|(p, _)| p.date >= since)
            .filter_map(|(p, truth)| {
                let (score, item, _) = self.best(p, Some(p.date))?;
                (score >= WORTH_ASKING).then_some((score, truth == Some(item)))
            })
            .collect();
        Curve::fit(points)
    }

    /// Each item's best due date for `p`, best first. `before`: going only by
    /// the payments before it.
    fn ranked(&self, p: &Paid, before: Option<Date>) -> Vec<(f32, Uuid, Open)> {
        let key = normalize::key(&p.description);
        let mut out: Vec<(f32, Uuid, Open)> = self
            .items
            .iter()
            .filter(|i| i.item.income == p.income && i.item.commodity == p.commodity)
            .filter_map(|i| {
                let known = &i.item.payments;
                let n = before.map_or(known.len(), |b| known.partition_point(|q| q.date < b));
                i.open(n, p.date)
                    .into_iter()
                    .map(|o| (i.score(n, p, &key, &o), i.item.id, o))
                    .max_by(|a, b| a.0.total_cmp(&b.0).then(b.2.due.cmp(&a.2.due)))
            })
            .collect();
        out.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        out
    }

    fn best(&self, p: &Paid, before: Option<Date>) -> Option<(f32, Uuid, Open)> {
        self.ranked(p, before).into_iter().next()
    }

    /// What `p` could be for.
    #[must_use]
    pub fn matches(&self, p: &Paid) -> Matches {
        let ranked = self.ranked(p, None);
        let worth_asking: Vec<(Uuid, Open)> = ranked
            .iter()
            .filter(|r| r.0 >= WORTH_ASKING)
            .map(|r| (r.1, r.2.clone()))
            .collect();
        let best = ranked.first().filter(|r| r.0 >= WORTH_ASKING).map(|r| {
            // Two that fit about as well: neither is sure.
            let rival = ranked.get(1).map_or(0.0, |r| r.0);
            let clear = ((r.0 - rival) / r.0 * 2.0).clamp(0.5, 1.0);
            let score = r.0 * clear;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a score in [0, 1] times less than 1000"
            )]
            let confidence = self.curve.as_ref().map_or_else(
                || (score.clamp(0.0, 1.0) * UNCALIBRATED_MATCH).round() as u16,
                |c| c.apply(score),
            );
            // Never certain about a new price.
            let same = r.2.expected == p.amount;
            let confidence = if same {
                confidence
            } else {
                confidence.min(CERTAIN - 1)
            };
            Match {
                item: r.1,
                due: r.2.due,
                guess: Guess {
                    value: r.1,
                    confidence,
                    reason: if same {
                        format!("due {}", r.2.due)
                    } else {
                        format!("due {}, {} expected", r.2.due, r.2.expected.normalize())
                    },
                },
            }
        });
        Matches { best, worth_asking }
    }

    #[must_use]
    pub fn item(&self, id: Uuid) -> Option<&Item> {
        self.items.iter().find(|i| i.item.id == id).map(|i| &i.item)
    }

    /// The due date of an item closest to `date`, of those near it and not
    /// paid.
    #[must_use]
    pub fn closest(&self, id: Uuid, date: Date) -> Option<Date> {
        let known = self.items.iter().find(|i| i.item.id == id)?;
        known
            .open(known.item.payments.len(), date)
            .into_iter()
            .map(|o| o.due)
            .min_by_key(|d| ((*d - date).whole_days().abs(), *d))
    }
}

/// Whether two payments have the same other side: the same counterparty or
/// account, or alike texts when neither has one.
fn same_side(a: &Paid, b: &Paid) -> bool {
    match (a.side, b.side) {
        (Some(x), Some(y)) if x != Value::None || y != Value::None => x == y,
        _ => {
            likeness(
                &normalize::key(&a.description),
                &normalize::key(&b.description),
            ) >= 0.8
        }
    }
}

/// Which of `payments` (sorted by date) paid something due on `dues`, going
/// back from the last: at most one per due date, each about as much as the
/// one after it. `like` says which could be.
fn walk(
    schedule: &Schedule,
    dues: &[Date],
    amount: Decimal,
    payments: &[Paid],
    like: impl Fn(&Paid) -> bool,
) -> Vec<usize> {
    let window = window(schedule);
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    let mut last = amount;
    for due in dues.iter().rev() {
        let around: Vec<(usize, &Paid)> = payments
            .iter()
            .enumerate()
            .filter(|(i, p)| {
                !taken.contains(i) && (p.date - *due).whole_days().abs() <= window && like(p)
            })
            .collect();
        let most = if around.len() == 1 {
            ONLY_AMOUNT
        } else {
            NEAR_AMOUNT
        };
        let cost = |p: &Paid| {
            let days = (p.date - *due).whole_days().abs() as f32;
            apart(p.amount, last) + 0.3 * days / window as f32
        };
        if let Some((i, p)) = around
            .into_iter()
            .filter(|(_, p)| apart(p.amount, last) <= most)
            .min_by(|a, b| cost(a.1).total_cmp(&cost(b.1)))
        {
            taken.insert(i);
            last = p.amount;
            out.push(i);
        }
    }
    out.sort_unstable();
    out
}

/// Which of `payments` (sorted by date, for nothing recurring yet) paid
/// `item`, through `today`.
#[must_use]
pub fn past(item: &Item, payments: &[Paid], today: Date) -> Vec<usize> {
    let named = names(item);
    let through = today + Duration::days(window(&item.schedule));
    let dues = item.schedule.dues(through);
    let already: Vec<Date> = item.payments.iter().map(|p| p.date).collect();
    let taken = paid(&item.schedule, &dues, &already);
    let dues: Vec<Date> = (0..)
        .zip(dues)
        .filter(|(i, _)| !taken.contains(i))
        .map(|(_, d)| d)
        .collect();
    let amount = item.amounts.last().map_or(Decimal::ZERO, |(_, a)| *a);
    walk(&item.schedule, &dues, amount, payments, |p| {
        p.income == item.income
            && p.commodity == item.commodity
            && match (item.counterparty, p.side) {
                (Some(c), side) => side == Some(Value::Id(c)),
                (None, _) => {
                    let key = normalize::key(&p.description);
                    named.iter().any(|n| likeness(&key, n) >= 0.8)
                }
            }
    })
}

/// How something seems to repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub schedule: Schedule,
    /// Which payments follow it.
    pub payments: Vec<usize>,
}

/// The schedules things usually have, the likeliest first.
const SCHEDULES: [(u16, Unit); 8] = [
    (1, Unit::Month),
    (1, Unit::Week),
    (2, Unit::Week),
    (4, Unit::Week),
    (3, Unit::Month),
    (6, Unit::Month),
    (2, Unit::Month),
    (1, Unit::Year),
];

/// How `payments[seed]` repeats, going by the payments like it (all sorted
/// by date). Monthly from its date, if nothing says.
#[must_use]
pub fn pattern(seed: usize, payments: &[Paid]) -> Pattern {
    let p = &payments[seed];
    let like = |q: &Paid| q.income == p.income && q.commodity == p.commodity && same_side(p, q);
    let mut best: Option<(f32, Pattern)> = None;
    for (every, unit) in SCHEDULES {
        // Counted back from the seed: as many due dates as there's history.
        let step = Schedule {
            first: p.date,
            every,
            unit,
            ends: None,
        };
        let first = payments.first().map_or(p.date, |f| f.date);
        let last = payments.last().map_or(p.date, |l| l.date);
        let mut dues = back(&step, first);
        dues.extend(step.dues(last).into_iter().skip(1));
        let found = walk(&step, &dues, p.amount, payments, like);
        let Some((from, to)) = found.first().zip(found.last()) else {
            continue;
        };
        if found.len() < 2 || !found.contains(&seed) {
            continue;
        }
        // Of the due dates while it lasted, how many were paid, and how
        // regularly.
        let window = window(&step);
        let while_lasted: Vec<Date> = dues
            .iter()
            .copied()
            .filter(|d| {
                *d >= payments[*from].date - Duration::days(window)
                    && *d <= payments[*to].date + Duration::days(window)
            })
            .collect();
        let days: i64 = found
            .iter()
            .filter_map(|i| {
                while_lasted
                    .iter()
                    .map(|d| (payments[*i].date - *d).whole_days().abs())
                    .min()
            })
            .sum();
        let off = days as f32 / found.len() as f32 / window as f32;
        let kept = found.len() as f32 / while_lasted.len().max(found.len()) as f32;
        let score = kept * (1.0 - 0.6 * off) * (1.0 - 1.0 / (found.len() as f32 + 1.0));
        if best.as_ref().is_none_or(|b| score > b.0 + 0.01) {
            // From the first one paid, on the day of the month most are.
            let first = dues
                .iter()
                .copied()
                .min_by_key(|d| (payments[*from].date - *d).whole_days().abs())
                .unwrap_or(p.date);
            best = Some((
                score,
                Pattern {
                    schedule: Schedule { first, ..step },
                    payments: found,
                },
            ));
        }
    }
    best.map_or_else(
        || Pattern {
            schedule: Schedule {
                first: p.date,
                every: 1,
                unit: Unit::Month,
                ends: None,
            },
            payments: vec![seed],
        },
        |b| b.1,
    )
}

/// The due dates of `step` from `from` to its first, going back.
fn back(step: &Schedule, from: Date) -> Vec<Date> {
    let mut out = vec![step.first];
    out.extend(
        (1..)
            .map_while(|n: i32| step.nth(-n))
            .take_while(|d| *d >= from - Duration::days(window(step))),
    );
    out.reverse();
    out
}

#[cfg(test)]
mod tests;
