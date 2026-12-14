use proptest::prelude::*;
use time::macros::date;

use super::*;
use crate::ids::TransactionId;

const D: Date = date!(2026 - 03 - 10);

fn entry(day: Date, q: &str) -> Entry {
    Entry {
        source: SplitRef {
            transaction: TransactionId::new(),
            position: 0,
        },
        date: day,
        quantity: q.parse().unwrap(),
    }
}

fn a(s: &str) -> Amount {
    s.parse().unwrap()
}

fn shifted(r: &Resolution) -> &[SplitRef] {
    match r {
        Resolution::Resolved { shifted } => shifted,
        other => panic!("not resolved: {other:?}"),
    }
}

#[test]
fn equal_on_the_day_matches() {
    let e = [entry(D, "-10.00")];
    assert_eq!(
        resolve(a("-10.00"), a("-10.00"), D, &e, 2),
        Resolution::Matches
    );
}

#[test]
fn charge_the_bank_had_not_posted() {
    // Downloaded the day before its stamp: a charge dated the check day isn't in the
    // bank's figure. Card balances are negative in the ledger.
    let late = entry(D, "-25.00");
    let e = [entry(D - Duration::days(2), "-40.00"), late.clone()];
    let r = resolve(a("-165.00"), a("-140.00"), D, &e, 2);
    assert_eq!(shifted(&r), [late.source]);
}

#[test]
fn payment_counted_early_and_charges_not_yet() {
    // Not a cutoff: the bank left out charges two days after the check date but
    // counted a payment three days after it.
    let charges = [
        entry(D + Duration::days(2), "-20.00"),
        entry(D + Duration::days(2), "-3.00"),
    ];
    let payment = entry(D + Duration::days(3), "500.00");
    let mut e = vec![entry(D - Duration::days(1), "-9.00")];
    e.extend(charges.iter().cloned());
    e.push(payment.clone());
    // Ledger at the end of D: -880.00. The bank: that, plus the payment.
    let r = resolve(a("-880.00"), a("-380.00"), D, &e, 2);
    assert_eq!(shifted(&r), [payment.source]);
}

#[test]
fn no_set_stays_open() {
    let e = [entry(D, "-25.00")];
    assert_eq!(
        resolve(a("-125.00"), a("-130.00"), D, &e, 2),
        Resolution::Open
    );
}

#[test]
fn postings_outside_the_window_dont_count() {
    let far = entry(D + Duration::days(NEAR_DAYS + 1), "-5.00");
    assert_eq!(
        resolve(a("-100.00"), a("-105.00"), D, &[far], 2),
        Resolution::Open
    );
}

#[test]
fn different_sets_are_ambiguous() {
    // 25 = 10 + 15 = 20 + 5, and no cutoff day reaches it.
    let e = [
        entry(D - Duration::days(3), "-10.00"),
        entry(D - Duration::days(2), "-20.00"),
        entry(D - Duration::days(1), "-5.00"),
        entry(D + Duration::days(1), "-15.00"),
    ];
    assert_eq!(
        resolve(a("-35.00"), a("-25.00"), D, &e, 2),
        Resolution::Ambiguous
    );
}

#[test]
fn equal_amounts_are_not_ambiguous() {
    // Which of two equal charges the bank had doesn't matter.
    let first = entry(D - Duration::days(1), "-1.75");
    let e = [
        entry(D - Duration::days(3), "-4.00"),
        first.clone(),
        entry(D, "-1.75"),
        entry(D + Duration::days(1), "6.00"),
    ];
    // Ledger: -7.50. The bank counted -4.00, one -1.75 and the 6.00 payment: 0.25.
    let r = resolve(a("-7.50"), a("0.25"), D, &e, 2);
    assert_eq!(shifted(&r).len(), 2);
}

#[test]
fn busy_windows_are_not_searched() {
    // Distinct amounts, so no two sets share a total, and no cutoff matches.
    let e: Vec<Entry> = (0..=SEARCH_POSTINGS)
        .map(|i| entry(D, &format!("-{}.{:02}", 10 + i, i)))
        .collect();
    let (r, work) = resolve_within(a("0.00"), a("0.01"), D, &e, 2, SEARCH_POSTINGS);
    assert_eq!(r, Resolution::TooBusy);
    assert_eq!(work, 0);
}

#[test]
fn the_largest_search_is_bounded() {
    // At the limit, distinct amounts give the most totals there can be.
    let e: Vec<Entry> = (0..SEARCH_POSTINGS)
        .map(|i| entry(D + Duration::days(1), &format!("-{}.{:02}", 1 << i, i)))
        .collect();
    let (r, work) = resolve_within(a("0.00"), a("0.01"), D, &e, 2, SEARCH_POSTINGS);
    assert_eq!(r, Resolution::Open);
    assert!(work < 1 << (SEARCH_POSTINGS + 1));
}

#[test]
fn many_equal_amounts_count_once() {
    // A cutoff resolves it, whatever the window's size.
    let e: Vec<Entry> = (0..500)
        .map(|_| entry(D + Duration::days(1), "-2.00"))
        .collect();
    let r = resolve(a("0.00"), a("-1000.00"), D, &e, 2);
    assert_eq!(shifted(&r).len(), 500);
}

#[test]
fn amounts_finer_than_the_scale_stay_open() {
    let e = [entry(D, "-0.005")];
    assert_eq!(resolve(a("-1.00"), a("-2.00"), D, &e, 2), Resolution::Open);
}

// ------------------------------------------- Against a brute force ----

/// The rule spelled out over every subset: a cutoff wins, else the number of
/// different multisets of amounts that reach the bank's figure.
fn brute(ledger: i128, bank: i128, posts: &[(i64, i128)]) -> &'static str {
    if ledger == bank {
        return "matches";
    }
    let inside: Vec<(i64, i128)> = posts
        .iter()
        .copied()
        .filter(|p| p.0.abs() <= NEAR_DAYS)
        .collect();
    let up_to: i128 = inside.iter().filter(|p| p.0 <= 0).map(|p| p.1).sum();
    let need = bank - (ledger - up_to);
    for cut in -NEAR_DAYS - 1..=NEAR_DAYS {
        if inside
            .iter()
            .filter(|p| p.0 <= cut)
            .map(|p| p.1)
            .sum::<i128>()
            == need
        {
            return "resolved";
        }
    }
    let mut sets: Vec<Vec<i128>> = Vec::new();
    for mask in 0u32..(1 << inside.len()) {
        let mut chosen: Vec<i128> = (0..inside.len())
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| inside[i].1)
            .filter(|u| *u != 0)
            .collect();
        if chosen.iter().sum::<i128>() == need {
            chosen.sort_unstable();
            if !sets.contains(&chosen) {
                sets.push(chosen);
            }
        }
    }
    match sets.len() {
        0 => "open",
        1 => "resolved",
        _ => "ambiguous",
    }
}

fn cents(u: i128) -> Amount {
    Amount::from_decimal(rust_decimal::Decimal::from_i128_with_scale(u, 2))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn agrees_with_brute_force(
        posts in prop::collection::vec((-5i64..=5, -40i128..=40), 0..=SEARCH_POSTINGS),
        ledger in -200i128..=200,
        pick in any::<u32>(),
        noise in -3i128..=3,
    ) {
        // Often a bank figure some subset reaches, sometimes one off.
        let inside: Vec<i128> = posts.iter().filter(|p| p.0.abs() <= NEAR_DAYS).map(|p| p.1).collect();
        let up_to: i128 = posts.iter().filter(|p| p.0.abs() <= NEAR_DAYS && p.0 <= 0).map(|p| p.1).sum();
        let chosen: i128 = inside.iter().enumerate().filter(|(i, _)| pick & (1 << i) != 0).map(|(_, u)| u).sum();
        let bank = ledger - up_to + chosen + noise;

        let entries: Vec<Entry> = posts.iter().map(|&(d, u)| Entry {
            source: SplitRef { transaction: TransactionId::new(), position: 0 },
            date: D + Duration::days(d),
            quantity: cents(u),
        }).collect();
        let r = resolve(cents(ledger), cents(bank), D, &entries, 2);
        let got = match &r {
            Resolution::Matches => "matches",
            Resolution::Resolved { .. } => "resolved",
            Resolution::Ambiguous => "ambiguous",
            Resolution::Open => "open",
            Resolution::TooBusy => "too busy",
        };
        prop_assert_eq!(got, brute(ledger, bank, &posts));

        // A resolution's shifted postings really account for the difference.
        if let Resolution::Resolved { shifted } = &r {
            let mut total = ledger;
            for (e, &(d, u)) in entries.iter().zip(&posts) {
                if shifted.contains(&e.source) {
                    total += if d <= 0 { -u } else { u };
                }
            }
            prop_assert_eq!(total, bank);
        }
    }
}
