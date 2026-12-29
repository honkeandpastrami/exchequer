//! How often it's due: an iCalendar recurrence rule (RFC 5545), such as
//! `FREQ=MONTHLY;INTERVAL=2;BYDAY=1FR`, worked out by the `rrule` crate.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use rrule::{RRuleError, RRuleSet};
use time::{Date, OffsetDateTime};

/// The parts a rule can have. No end (that's a schedule's own), and nothing
/// more often than daily.
const PARTS: [&str; 9] = [
    "FREQ",
    "INTERVAL",
    "BYMONTH",
    "BYWEEKNO",
    "BYYEARDAY",
    "BYMONTHDAY",
    "BYDAY",
    "BYSETPOS",
    "WKST",
];
const MOST_INTERVAL: u16 = 366;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("not a recurrence rule such as FREQ=MONTHLY;INTERVAL=2: {0}")]
    Invalid(String),
    #[error("{0} isn't supported")]
    Unsupported(String),
    #[error("it's never due")]
    Never,
}

/// A recurrence rule. A day of the month that a month doesn't have (the
/// 31st) is its last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    parts: BTreeMap<String, String>,
}

impl Rule {
    /// Every month.
    #[must_use]
    pub fn monthly() -> Self {
        Self {
            parts: BTreeMap::from([("FREQ".to_owned(), "MONTHLY".to_owned())]),
        }
    }

    fn get(&self, part: &str) -> Option<&str> {
        self.parts.get(part).map(String::as_str)
    }

    /// The rules that together give its dates: one for each day of the month
    /// some months don't have, so that they fall on those months' last.
    fn spelled_out(&self, first: Date) -> Vec<String> {
        let alone = !["BYDAY", "BYSETPOS", "BYWEEKNO", "BYYEARDAY"]
            .iter()
            .any(|p| self.parts.contains_key(*p));
        let yearly = self.get("FREQ") == Some("YEARLY");
        if !alone || !(yearly || self.get("FREQ") == Some("MONTHLY")) {
            return vec![self.to_string()];
        }
        let list = |part: &str| -> Option<Vec<String>> {
            Some(self.get(part)?.split(',').map(str::to_owned).collect())
        };
        let given = list("BYMONTHDAY");
        let months = list("BYMONTH").or_else(|| {
            (yearly && given.is_none()).then(|| vec![u8::from(first.month()).to_string()])
        });
        let days = given.unwrap_or_else(|| vec![first.day().to_string()]);
        let missing = |d: &String| d.parse::<u8>().is_ok_and(|d| d > 28);
        if !days.iter().any(missing) {
            return vec![self.to_string()];
        }
        // The last of a set is each year's, not each month's: a rule a month.
        let months: Vec<Option<String>> = match months {
            Some(m) => m.into_iter().map(Some).collect(),
            None if yearly => (1..=12).map(|m| Some(m.to_string())).collect(),
            None => vec![None],
        };
        let mut out = Vec::new();
        for month in months {
            for day in &days {
                let mut rule = self.clone();
                if let Some(m) = &month {
                    rule.parts.insert("BYMONTH".to_owned(), m.clone());
                }
                if missing(day) {
                    let through = day.parse::<u8>().unwrap_or(31);
                    let up_to: Vec<String> = (28..=through).map(|d| d.to_string()).collect();
                    rule.parts.insert("BYMONTHDAY".to_owned(), up_to.join(","));
                    rule.parts.insert("BYSETPOS".to_owned(), "-1".to_owned());
                } else {
                    rule.parts.insert("BYMONTHDAY".to_owned(), day.clone());
                }
                out.push(rule.to_string());
            }
        }
        out
    }

    /// Checks that it's due at all from `first` on.
    ///
    /// # Errors
    /// If a part's value isn't one, or no date fits it.
    pub fn check(&self, first: Date) -> Result<(), RuleError> {
        for r in self.spelled_out(first) {
            set(&r, first).map_err(|e| RuleError::Invalid(e.to_string()))?;
        }
        self.dates(first).next().map(|_| ()).ok_or(RuleError::Never)
    }

    /// Its dates from `first` on, in order, each once.
    pub fn dates(&self, first: Date) -> impl Iterator<Item = Date> {
        let mut each: Vec<_> = self
            .spelled_out(first)
            .iter()
            .filter_map(|r| set(r, first).ok())
            .map(|s| dates(s).peekable())
            .collect();
        std::iter::from_fn(move || {
            let next = each.iter_mut().filter_map(|d| d.peek().copied()).min()?;
            for d in &mut each {
                while d.next_if(|x| *x <= next).is_some() {}
            }
            Some(next)
        })
    }
}

/// `rule` from `first` on, as the library takes it.
fn set(rule: &str, first: Date) -> Result<RRuleSet, RRuleError> {
    let (y, m, d) = (first.year(), u8::from(first.month()), first.day());
    let text = format!("DTSTART:{y:04}{m:02}{d:02}T000000Z\nRRULE:{rule}");
    text.parse().map(RRuleSet::limit)
}

fn dates(set: RRuleSet) -> impl Iterator<Item = Date> {
    set.into_iter()
        .map_while(|d| OffsetDateTime::from_unix_timestamp(d.timestamp()).ok())
        .map(OffsetDateTime::date)
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for part in PARTS {
            if let Some(v) = self.get(part) {
                write!(f, "{}{part}={v}", if first { "" } else { ";" })?;
                first = false;
            }
        }
        Ok(())
    }
}

impl FromStr for Rule {
    type Err = RuleError;

    fn from_str(s: &str) -> Result<Self, RuleError> {
        let s = s.trim().to_uppercase();
        let mut parts = BTreeMap::new();
        for part in s.trim_start_matches("RRULE:").split(';') {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| RuleError::Invalid(s.clone()))?;
            if !PARTS.contains(&k) {
                return Err(RuleError::Unsupported(k.to_owned()));
            }
            // `+1FR` is `1FR`.
            if parts.insert(k.to_owned(), v.replace('+', "")).is_some() {
                return Err(RuleError::Invalid(s));
            }
        }
        let rule = Self { parts };
        match rule.get("FREQ") {
            Some("DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY") => {}
            Some(f) => return Err(RuleError::Unsupported(format!("FREQ={f}"))),
            None => return Err(RuleError::Invalid(s)),
        }
        if let Some(n) = rule.get("INTERVAL")
            && !n
                .parse::<u16>()
                .is_ok_and(|n| (1..=MOST_INTERVAL).contains(&n))
        {
            return Err(RuleError::Unsupported(format!("INTERVAL={n}")));
        }
        Ok(rule)
    }
}
