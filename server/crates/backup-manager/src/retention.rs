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
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: OffsetDateTime = datetime!(2026-06-30 12:00 UTC);
    const ROOMY: Limits = Limits {
        max_age_days: 365,
        max_bytes: u64::MAX,
    };

    fn daily(days: i64) -> Vec<Kept> {
        (0..days)
            .map(|d| Kept {
                at: NOW - Duration::days(d),
                bytes: 10,
                before_migration: false,
            })
            .collect()
    }

    /// The ages in days of those left.
    fn left(backups: &[Kept], limits: Limits) -> Vec<i64> {
        let gone = expired(backups, NOW, limits);
        backups
            .iter()
            .enumerate()
            .filter(|(i, _)| !gone.contains(i))
            .map(|(_, b)| (NOW - b.at).whole_days())
            .collect()
    }

    #[test]
    fn thins_with_age() {
        let left = left(&daily(500), ROOMY);
        let between = |a, b| left.iter().filter(|d| (a..=b).contains(*d)).count();
        assert_eq!(between(0, 7), 8, "all of the last week");
        assert!((11..=16).contains(&between(8, 90)), "{left:?}");
        assert!((8..=10).contains(&between(91, 365)), "{left:?}");
        assert_eq!(between(366, 500), 0, "none past the age limit");
    }

    /// Run every day, thinning leaves about what one run over them all does:
    /// it never eats the backup that was to stand for a month.
    #[test]
    fn stable_when_run_daily() {
        let mut kept: Vec<Kept> = Vec::new();
        for d in (0..500).rev() {
            let now = NOW - Duration::days(d);
            kept.insert(
                0,
                Kept {
                    at: now,
                    bytes: 10,
                    before_migration: false,
                },
            );
            let gone = expired(&kept, now, ROOMY);
            let mut i = 0;
            kept.retain(|_| {
                i += 1;
                !gone.contains(&(i - 1))
            });
        }
        let ages: Vec<i64> = kept.iter().map(|b| (NOW - b.at).whole_days()).collect();
        for w in ages.windows(2) {
            assert!(w[1] - w[0] <= 40, "a gap: {ages:?}");
        }
        assert!(*ages.last().unwrap() > 320, "{ages:?}");
        assert!(ages.len() < 40, "{ages:?}");
    }

    #[test]
    fn before_a_migration_stays_90_days() {
        let mut b = daily(120);
        for k in &mut b {
            k.before_migration = true;
        }
        let left = left(&b, ROOMY);
        assert_eq!(left.iter().filter(|d| **d <= 90).count(), 91);
        assert!(left.iter().filter(|d| **d > 90).count() <= 2);
    }

    #[test]
    fn size_takes_the_oldest_first() {
        let limits = Limits {
            max_bytes: 35,
            ..ROOMY
        };
        assert_eq!(left(&daily(6), limits), [0, 1, 2]);
    }

    #[test]
    fn never_the_newest() {
        let tiny = Limits {
            max_age_days: 1,
            max_bytes: 1,
        };
        let old: Vec<Kept> = daily(40).split_off(30);
        assert_eq!(left(&old, tiny), [30]);
        assert!(expired(&[], NOW, tiny).is_empty());
    }
}
