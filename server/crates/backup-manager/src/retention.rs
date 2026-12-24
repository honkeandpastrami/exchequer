//! Which backups to delete (design §14.2). Two limits, both the operator's:
//! an age and a total size. Within the age, older backups thin out.

use std::collections::HashSet;

use time::{Duration, OffsetDateTime};

/// Every backup is kept this long.
const ALL: Duration = Duration::days(7);
/// One a week is kept this long; after that, one a month. Those made before
/// a migration don't thin out until then.
const WEEKLY: Duration = Duration::days(90);

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_age_days: u32,
    pub max_bytes: u64,
}

/// What the rules need to know of a stored backup.
#[derive(Debug, Clone, Copy)]
pub struct Kept {
    pub at: OffsetDateTime,
    pub bytes: u64,
    pub before_migration: bool,
}

/// Which of `backups` (newest first) the limits delete, by index. Never the
/// newest.
pub fn expired(backups: &[Kept], now: OffsetDateTime, limits: Limits) -> Vec<usize> {
    let max_age = Duration::days(i64::from(limits.max_age_days));
    let mut weeks = HashSet::new();
    let mut months = HashSet::new();
    let mut out: Vec<usize> = Vec::new();
    for (i, b) in backups.iter().enumerate() {
        let age = now - b.at;
        // The newest backup of each week, and of each month, stands for it.
        let first_of_week = weeks.insert(b.at.to_julian_day().div_euclid(7));
        let first_of_month = months.insert((b.at.year(), b.at.month()));
        let keep = age <= max_age
            && (age <= ALL
                || (age <= WEEKLY && (first_of_week || b.before_migration))
                || first_of_month);
        if i > 0 && !keep {
            out.push(i);
        }
    }
    let gone: HashSet<usize> = out.iter().copied().collect();
    let left: Vec<usize> = (0..backups.len()).filter(|i| !gone.contains(i)).collect();
    out.extend(left[oversized(left.iter().map(|&i| backups[i].bytes), limits)..].iter());
    out
}

/// How many of the backups with these sizes, newest first, fit the size
/// limit: the older ones go. At least 1.
pub fn oversized(sizes: impl Iterator<Item = u64>, limits: Limits) -> usize {
    let mut total = 0_u64;
    let mut n = 0;
    for bytes in sizes {
        total = total.saturating_add(bytes);
        if n > 0 && total > limits.max_bytes {
            break;
        }
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests;
