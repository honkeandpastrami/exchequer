//! Whether a balance check is resolved (design §7.1).
//!
//! A bank's figure and the ledger can disagree on the day only because some
//! postings near it fall on the other side for the bank: a charge it hadn't
//! posted yet, a payment it counted early. The check is resolved when one set
//! of the window's postings (within [`NEAR_DAYS`] of the check date) accounts
//! for the whole difference: the ledger before the window plus that set
//! equals the bank's figure exactly.
//!
//! First every cutoff day is tried (the bank counted everything up to some
//! day). Otherwise a table of every total the window's postings reach, in the
//! smallest unit, finds the set; postings of equal amount are one group, so
//! which of two equal charges the bank counted isn't an ambiguity. The table
//! only runs on windows of at most [`SEARCH_POSTINGS`] postings: it holds at
//! most 2^n totals, and on busier windows some set reaches almost any figure,
//! so a match there would mean nothing.

use time::{Date, Duration};

use crate::amount::Amount;
use crate::discrepancy::{Entry, NEAR_DAYS};
use crate::settlement::SplitRef;

/// The most postings (amount not zero) a window may have for the table to
/// search it. Measured on a real ledger, figures nothing explains still found a
/// set about 1% of the time up to 10 postings, 3–10% at 11–15 and 18% at
/// 16–20. The table takes at most 2^(n+1) steps of 16 bytes.
pub const SEARCH_POSTINGS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// The ledger equals the bank's figure on the day.
    Matches,
    /// One set of the window's postings accounts for the difference. These
    /// are the postings the bank counted on the other side of the check date
    /// from the ledger: dated up to it but not counted, or dated after it but
    /// counted.
    Resolved { shifted: Vec<SplitRef> },
    /// Several different sets account for it.
    Ambiguous,
    /// No set accounts for it (yet: later imports may bring the postings).
    Open,
    /// No cutoff day accounts for it and the window has more than
    /// [`SEARCH_POSTINGS`] postings to search.
    TooBusy,
}

/// How the check stands. `ledger` is the ledger's balance at the end of
/// `date` and `bank` the bank's figure, both signed as the ledger signs them;
/// `window` holds the account's postings dated within [`NEAR_DAYS`] of
/// `date` (others are ignored); `scale` is the commodity's precision.
#[must_use]
pub fn resolve(
    ledger: Amount,
    bank: Amount,
    date: Date,
    window: &[Entry],
    scale: u32,
) -> Resolution {
    resolve_within(ledger, bank, date, window, scale, SEARCH_POSTINGS).0
}

/// [`resolve`] with its own posting limit, also returning the table steps
/// taken.
#[must_use]
pub fn resolve_within(
    ledger: Amount,
    bank: Amount,
    date: Date,
    window: &[Entry],
    scale: u32,
    max_postings: usize,
) -> (Resolution, usize) {
    if ledger == bank {
        return (Resolution::Matches, 0);
    }
    let near = Duration::days(NEAR_DAYS);
    let mut posts: Vec<(Date, i128, SplitRef)> = Vec::new();
    for e in window {
        if (e.date - date).abs() > near {
            continue;
        }
        let Some(u) = units(e.quantity, scale) else {
            return (Resolution::Open, 0);
        };
        posts.push((e.date, u, e.source));
    }
    let (Some(ledger), Some(bank)) = (units(ledger, scale), units(bank, scale)) else {
        return (Resolution::Open, 0);
    };
    posts.sort_by_key(|p| (p.0, p.2));
    // What the counted set must add up to: the bank's figure less the ledger
    // before the window.
    let up_to_date: i128 = posts.iter().filter(|p| p.0 <= date).map(|p| p.1).sum();
    let need = bank - (ledger - up_to_date);

    if let Some(shifted) = cutoff(&posts, date, need) {
        return (Resolution::Resolved { shifted }, posts.len());
    }
    if posts.iter().filter(|p| p.1 != 0).count() > max_postings {
        return (Resolution::TooBusy, 0);
    }
    let (found, work) = table(&posts, need);
    let resolution = match found {
        Search::TooBusy => Resolution::TooBusy,
        Search::None => Resolution::Open,
        Search::Several => Resolution::Ambiguous,
        Search::One(counts) => Resolution::Resolved {
            shifted: pick(&posts, date, &counts),
        },
    };
    (resolution, work)
}

/// `a` in the smallest unit (None if it has more decimals than `scale`).
fn units(a: Amount, scale: u32) -> Option<i128> {
    let mut d = a.as_decimal();
    d.rescale(scale);
    (d.scale() == scale && Amount::from_decimal(d) == a).then(|| d.mantissa())
}

/// The cutoff day nearest `date` whose postings up to it add up to `need`,
/// as the postings shifted across `date`.
fn cutoff(posts: &[(Date, i128, SplitRef)], date: Date, need: i128) -> Option<Vec<SplitRef>> {
    let near = Duration::days(NEAR_DAYS);
    let mut best: Option<Date> = None;
    let mut day = date - near - Duration::days(1);
    while day <= date + near {
        let total: i128 = posts.iter().filter(|p| p.0 <= day).map(|p| p.1).sum();
        if total == need && best.is_none_or(|b| (day - date).abs() < (b - date).abs()) {
            best = Some(day);
        }
        day += Duration::days(1);
    }
    let cut = best?;
    Some(
        posts
            .iter()
            .filter(|p| (p.0 <= date) != (p.0 <= cut))
            .map(|p| p.2)
            .collect(),
    )
}

enum Search {
    None,
    /// How many of each amount group (in [`groups`] order) were counted.
    One(Vec<usize>),
    Several,
    TooBusy,
}

/// The window's amounts with how many postings have each, zeros left out
/// (they never change a total).
fn groups(posts: &[(Date, i128, SplitRef)]) -> Vec<(i128, usize)> {
    let mut amounts: Vec<i128> = posts.iter().map(|p| p.1).filter(|u| *u != 0).collect();
    amounts.sort_unstable();
    let mut out: Vec<(i128, usize)> = Vec::new();
    for a in amounts {
        match out.last_mut() {
            Some((v, n)) if *v == a => *n += 1,
            _ => out.push((a, 1)),
        }
    }
    out
}

/// Every reachable total after each group, sorted, with how many different
/// choices reach it (counted up to 2). Each layer holds at most 2^n totals.
fn table(posts: &[(Date, i128, SplitRef)], need: i128) -> (Search, usize) {
    let groups = groups(posts);
    let (Ok(need), Some(amounts)) = (
        i64::try_from(need),
        groups
            .iter()
            .map(|g| i64::try_from(g.0).ok())
            .collect::<Option<Vec<i64>>>(),
    ) else {
        return (Search::TooBusy, 0);
    };
    let mut layers: Vec<Vec<(i64, u8)>> = vec![vec![(0, 1)]];
    let mut buf: Vec<(i64, u8)> = Vec::new();
    let mut work = 0usize;
    for (&amount, &(_, n)) in amounts.iter().zip(&groups) {
        let prev = layers.last().map_or(&[][..], Vec::as_slice);
        work = work.saturating_add(prev.len().saturating_mul(n + 1));
        let mut next: Vec<(i64, u8)> = prev.to_vec();
        let mut shift = 0i64;
        for _ in 0..n {
            let Some(s) = shift.checked_add(amount) else {
                return (Search::TooBusy, work);
            };
            shift = s;
            let shifted: Option<Vec<(i64, u8)>> = prev
                .iter()
                .map(|&(t, c)| t.checked_add(shift).map(|t| (t, c)))
                .collect();
            let Some(shifted) = shifted else {
                return (Search::TooBusy, work);
            };
            merge(&next, &shifted, &mut buf);
            std::mem::swap(&mut next, &mut buf);
        }
        next.shrink_to_fit();
        layers.push(next);
    }
    let last = layers.last().map_or(&[][..], Vec::as_slice);
    let count = last
        .binary_search_by_key(&need, |e| e.0)
        .map_or(0, |i| last[i].1);
    let found = match count {
        0 => Search::None,
        1 => Search::One(back(&layers, &amounts, &groups, need)),
        _ => Search::Several,
    };
    (found, work)
}

/// Two sorted lists of totals merged into `out`, adding counts (up to 2).
fn merge(a: &[(i64, u8)], b: &[(i64, u8)], out: &mut Vec<(i64, u8)>) {
    out.clear();
    out.reserve(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (x, y) = (a[i], b[j]);
        if x.0 == y.0 {
            out.push((x.0, x.1.saturating_add(y.1).min(2)));
            i += 1;
            j += 1;
        } else if x.0 < y.0 {
            out.push(x);
            i += 1;
        } else {
            out.push(y);
            j += 1;
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
}

/// The one choice reaching `need`: how many of each group were counted.
fn back(
    layers: &[Vec<(i64, u8)>],
    amounts: &[i64],
    groups: &[(i128, usize)],
    need: i64,
) -> Vec<usize> {
    let mut counts = vec![0; groups.len()];
    let mut s = need;
    for g in (0..groups.len()).rev() {
        let prev = &layers[g];
        let mut t = s;
        for k in 0..=groups[g].1 {
            if prev.binary_search_by_key(&t, |e| e.0).is_ok() {
                counts[g] = k;
                s = t;
                break;
            }
            match t.checked_sub(amounts[g]) {
                Some(next) => t = next,
                None => break,
            }
        }
    }
    counts
}

/// Which postings the bank counted, given how many of each amount: of equal
/// amounts, the earliest. Returned as the postings shifted across `date`.
fn pick(posts: &[(Date, i128, SplitRef)], date: Date, counts: &[usize]) -> Vec<SplitRef> {
    let groups = groups(posts);
    let mut left: Vec<usize> = counts.to_vec();
    let mut shifted = Vec::new();
    // `posts` is sorted by date, so each group's earliest come first.
    for p in posts {
        let counted = p.1 != 0
            && groups.binary_search_by_key(&p.1, |g| g.0).is_ok_and(|g| {
                let take = left[g] > 0;
                if take {
                    left[g] -= 1;
                }
                take
            });
        if counted != (p.0 <= date) && p.1 != 0 {
            shifted.push(p.2);
        }
    }
    shifted
}

#[cfg(test)]
mod tests;
