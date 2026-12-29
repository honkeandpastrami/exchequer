use suggest::CONFIDENT;
use time::macros::date;

use super::*;

const USD: Uuid = Uuid::from_u128(1);
const CARD: Uuid = Uuid::from_u128(2);
const VIDEO: Uuid = Uuid::from_u128(10);
const SHOP: Uuid = Uuid::from_u128(11);

fn paid(date: Date, amount: i64, text: &str, side: Option<Uuid>) -> Paid {
    Paid {
        date,
        amount: Decimal::new(amount, 2),
        description: text.to_owned(),
        account: Some(CARD),
        commodity: USD,
        income: false,
        side: side.map(Value::Id),
    }
}

fn item(id: u128, name: &str, amount: i64, counterparty: Uuid, payments: Vec<Paid>) -> Item {
    Item {
        id: Uuid::from_u128(id),
        name: name.to_owned(),
        income: false,
        commodity: USD,
        schedule: Schedule {
            first: date!(2026 - 01 - 05),
            every: 1,
            unit: Unit::Month,
            ends: None,
        },
        amount: Decimal::new(amount, 2),
        amount_from: date!(2026 - 01 - 05),
        counterparty: Some(counterparty),
        category: None,
        purpose: None,
        counterparty_name: Some(name.to_owned()),
        payments,
    }
}

/// A payment on the 5th of each of the first `n` months of 2026.
fn months(n: u8, amount: i64, text: &str, side: Uuid) -> Vec<Paid> {
    (1..=n)
        .map(|m| {
            let month = time::Month::try_from(m).unwrap();
            let day = Date::from_calendar_date(2026, month, 5).unwrap();
            paid(day, amount, text, Some(side))
        })
        .collect()
}

#[test]
fn the_usual_payment_on_time_is_it() {
    let m = Matcher::train(
        vec![item(
            1,
            "Video",
            1549,
            VIDEO,
            months(3, 1549, "VIDEO.COM 123", VIDEO),
        )],
        &[],
    );
    let found = m.matches(&paid(date!(2026 - 04 - 06), 1549, "VIDEO.COM 456", None));
    let best = found.best.unwrap();
    assert_eq!(
        (best.item, best.due),
        (Uuid::from_u128(1), date!(2026 - 04 - 05))
    );
    assert!(best.guess.confidence > 800);
    // Too few matches to be sure.
    assert!(best.guess.confidence < CONFIDENT);
}

#[test]
fn a_new_price_is_still_it_but_less_sure() {
    let m = Matcher::train(
        vec![item(
            1,
            "Video",
            1549,
            VIDEO,
            months(3, 1549, "VIDEO.COM", VIDEO),
        )],
        &[],
    );
    let at = |amount| {
        m.matches(&paid(date!(2026 - 04 - 05), amount, "VIDEO.COM", None))
            .best
            .unwrap()
            .guess
            .confidence
    };
    assert!(at(1799) >= 500 && at(1799) < at(1549));
}

#[test]
fn nothing_is_due_twice_nor_far_from_its_date() {
    let m = Matcher::train(
        vec![item(
            1,
            "Video",
            1549,
            VIDEO,
            months(4, 1549, "VIDEO.COM", VIDEO),
        )],
        &[],
    );
    // April's is paid, and May's is too far.
    let found = m.matches(&paid(date!(2026 - 04 - 08), 1549, "VIDEO.COM", None));
    assert_eq!(found.best, None);
}

#[test]
fn another_purchase_at_the_same_shop_is_not_it() {
    let m = Matcher::train(
        vec![item(
            1,
            "Shop Plus",
            1499,
            SHOP,
            months(3, 1499, "SHOP PLUS", SHOP),
        )],
        &[],
    );
    let found = m.matches(&paid(
        date!(2026 - 04 - 05),
        8312,
        "SHOP MARKETPLACE",
        Some(SHOP),
    ));
    assert!(found.best.is_none_or(|b| b.guess.confidence < 500));
}

#[test]
fn of_two_at_the_same_counterparty_the_amount_decides() {
    let m = Matcher::train(
        vec![
            item(
                1,
                "Storage",
                299,
                SHOP,
                months(3, 299, "SHOP.COM/BILL", SHOP),
            ),
            item(
                2,
                "Music",
                1099,
                SHOP,
                months(3, 1099, "SHOP.COM/BILL", SHOP),
            ),
        ],
        &[],
    );
    let of = |amount| {
        let found = m.matches(&paid(date!(2026 - 04 - 05), amount, "SHOP.COM/BILL", None));
        assert_eq!(found.worth_asking.len(), 2);
        found.best.unwrap()
    };
    assert_eq!(of(299).item, Uuid::from_u128(1));
    assert_eq!(of(1099).item, Uuid::from_u128(2));
    // In between, neither is sure.
    assert!(of(600).guess.confidence < 500);
}

#[test]
fn with_enough_matches_it_can_be_confident() {
    let items = (0..4)
        .map(|i| {
            let side = Uuid::from_u128(100 + i);
            let name = ["Video", "Rent", "Phone", "Gym"][usize::try_from(i).unwrap()];
            item(i, name, 1500 + i64::try_from(i).unwrap(), side, {
                months(8, 1500 + i64::try_from(i).unwrap(), name, side)
            })
        })
        .collect();
    let m = Matcher::train(items, &months(8, 4000, "GROCERY", SHOP));
    let found = m.matches(&paid(date!(2026 - 09 - 05), 1501, "Rent", None));
    assert!(found.best.unwrap().guess.confidence >= CONFIDENT);
}

#[test]
fn past_payments_follow_the_price_back() {
    let mut all = months(4, 1549, "VIDEO.COM", VIDEO);
    all[2].amount = Decimal::new(1799, 2);
    all[3].amount = Decimal::new(1799, 2);
    all.push(paid(date!(2026 - 03 - 07), 9900, "VIDEO.COM", Some(VIDEO)));
    all.sort_by_key(|p| p.date);
    let found = past(
        &item(1, "Video", 1799, VIDEO, vec![]),
        &all,
        date!(2026 - 04 - 20),
    );
    let amounts: Vec<Decimal> = found.iter().map(|i| all[*i].amount).collect();
    assert_eq!(
        amounts,
        [1549, 1549, 1799, 1799].map(|a| Decimal::new(a, 2))
    );
}

#[test]
fn how_it_repeats() {
    let monthly = months(6, 1549, "VIDEO.COM", VIDEO);
    let p = pattern(5, &monthly);
    assert_eq!((p.schedule.every, p.schedule.unit), (1, Unit::Month));
    assert_eq!(p.schedule.first, date!(2026 - 01 - 05));
    assert_eq!(p.payments.len(), 6);

    let weekly: Vec<Paid> = (0..10)
        .map(|w| {
            paid(
                date!(2026 - 01 - 05) + Duration::days(7 * w),
                5000,
                "CLEANER",
                None,
            )
        })
        .collect();
    let p = pattern(9, &weekly);
    assert_eq!((p.schedule.every, p.schedule.unit), (1, Unit::Week));

    let fortnightly: Vec<Paid> = (0..10)
        .map(|w| {
            paid(
                date!(2026 - 01 - 05) + Duration::days(14 * w),
                250_000,
                "PAYROLL",
                None,
            )
        })
        .collect();
    let p = pattern(9, &fortnightly);
    assert_eq!((p.schedule.every, p.schedule.unit), (2, Unit::Week));

    let yearly = [
        paid(date!(2024 - 06 - 01), 9900, "CLUB", Some(SHOP)),
        paid(date!(2025 - 06 - 02), 9900, "CLUB", Some(SHOP)),
        paid(date!(2026 - 06 - 01), 10900, "CLUB", Some(SHOP)),
    ];
    let p = pattern(2, &yearly);
    assert_eq!((p.schedule.every, p.schedule.unit), (1, Unit::Year));

    let quarterly: Vec<Paid> = months(10, 7700, "WATER", SHOP)
        .into_iter()
        .step_by(3)
        .collect();
    let p = pattern(3, &quarterly);
    assert_eq!((p.schedule.every, p.schedule.unit), (3, Unit::Month));

    let once = pattern(0, &yearly[..1]);
    assert_eq!((once.schedule.every, once.schedule.unit), (1, Unit::Month));
    assert_eq!(once.payments, [0]);
}
