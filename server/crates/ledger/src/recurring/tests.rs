use time::macros::date;

use super::*;

fn monthly(first: Date) -> Schedule {
    Schedule {
        first,
        every: 1,
        unit: Unit::Month,
        ends: None,
    }
}

fn paid(date: Date, amount: &str) -> Payment {
    Payment {
        date,
        amount: amount.parse().unwrap(),
    }
}

fn expects(schedule: Schedule, payments: &[Payment], known_to: Option<Date>) -> Expectation<'_> {
    Expectation {
        schedule,
        amount: "15.49".parse().unwrap(),
        amount_from: schedule.first,
        payments,
        known_to,
    }
}

#[test]
fn the_31st_is_the_last_day_of_shorter_months() {
    let dues = monthly(date!(2026 - 01 - 31)).dues(date!(2026 - 04 - 30));
    assert_eq!(
        dues,
        [
            date!(2026 - 01 - 31),
            date!(2026 - 02 - 28),
            date!(2026 - 03 - 31),
            date!(2026 - 04 - 30)
        ]
    );
    let yearly = Schedule {
        unit: Unit::Year,
        ..monthly(date!(2024 - 02 - 29))
    };
    assert_eq!(
        yearly.next(date!(2025 - 01 - 01)),
        Some(date!(2025 - 02 - 28))
    );
}

#[test]
fn nothing_is_due_after_it_ends() {
    let s = Schedule {
        ends: Some(date!(2026 - 02 - 10)),
        ..monthly(date!(2026 - 01 - 01))
    };
    assert_eq!(s.dues(date!(2026 - 12 - 31)).len(), 2);
    assert_eq!(s.next(date!(2026 - 02 - 02)), None);
}

#[test]
fn a_late_payment_is_for_the_due_date_before_it() {
    let s = monthly(date!(2026 - 01 - 01));
    let dues = s.dues(date!(2026 - 04 - 30));
    // With or without the next month's.
    let late = [date!(2026 - 01 - 02), date!(2026 - 02 - 20)];
    assert_eq!(align(&s, &dues, &late), [Some(0), Some(1)]);
    let both = [late[0], late[1], date!(2026 - 03 - 01)];
    assert_eq!(align(&s, &dues, &both), [Some(0), Some(1), Some(2)]);
}

#[test]
fn a_payment_just_before_is_early() {
    let s = monthly(date!(2026 - 01 - 01));
    let dues = s.dues(date!(2026 - 04 - 30));
    let paid = [
        date!(2026 - 01 - 01),
        date!(2026 - 01 - 30),
        date!(2026 - 02 - 28),
    ];
    assert_eq!(align(&s, &dues, &paid), [Some(0), Some(1), Some(2)]);
}

#[test]
fn a_double_charge_pays_nothing() {
    let s = monthly(date!(2026 - 01 - 01));
    let dues = s.dues(date!(2026 - 04 - 30));
    let paid = [
        date!(2026 - 01 - 01),
        date!(2026 - 02 - 01),
        date!(2026 - 02 - 01),
    ];
    let to = align(&s, &dues, &paid);
    assert_eq!(to.iter().filter(|d| d.is_none()).count(), 1);
    assert_eq!(to[0], Some(0));
}

#[test]
fn what_was_last_paid_is_expected_next_until_its_set() {
    let s = monthly(date!(2026 - 01 - 01));
    let payments = [
        paid(date!(2026 - 01 - 01), "15.49"),
        paid(date!(2026 - 02 - 01), "17.99"),
    ];
    let mut e = expects(s, &payments, None);
    let today = date!(2026 - 02 - 10);
    let expected = |e: &Expectation| -> Vec<String> {
        e.dues(today, date!(2026 - 04 - 30))
            .iter()
            .map(|d| d.expected.to_string())
            .collect()
    };
    assert_eq!(expected(&e), ["15.49", "15.49", "17.99", "17.99"]);
    // Set again: from then on.
    e.amount = "20.00".parse().unwrap();
    e.amount_from = date!(2026 - 03 - 15);
    assert_eq!(expected(&e), ["15.49", "15.49", "17.99", "20.00"]);
}

#[test]
fn its_late_only_once_the_records_go_past_it() {
    let s = monthly(date!(2026 - 01 - 01));
    let payments = [paid(date!(2026 - 01 - 01), "15.49")];
    let today = date!(2026 - 02 - 20);
    let status = |known: Option<Date>| {
        let dues = expects(s, &payments, known).dues(today, today);
        (dues[1].status, standing(&s, &dues, today))
    };
    assert_eq!(status(None), (Status::Unknown, Standing::Current));
    assert_eq!(
        status(Some(date!(2026 - 02 - 04))),
        (Status::Unknown, Standing::Current)
    );
    assert_eq!(
        status(Some(date!(2026 - 02 - 15))),
        (Status::Late, Standing::Late)
    );
}

#[test]
fn a_few_missed_in_a_row_look_ended_and_one_skipped_does_not() {
    let s = monthly(date!(2026 - 01 - 01));
    let today = date!(2026 - 04 - 20);
    let known = Some(today);
    let one = [paid(date!(2026 - 01 - 01), "15.49")];
    let dues = expects(s, &one, known).dues(today, today);
    assert_eq!(standing(&s, &dues, today), Standing::LooksEnded);
    let again = [one[0], paid(date!(2026 - 04 - 01), "15.49")];
    let dues = expects(s, &again, known).dues(today, today);
    assert_eq!(dues[1].status, Status::Skipped);
    assert_eq!(standing(&s, &dues, today), Standing::Current);
}

#[test]
fn it_ends_when_its_last_due_date_is_paid() {
    let s = Schedule {
        ends: Some(date!(2026 - 02 - 01)),
        ..monthly(date!(2026 - 01 - 01))
    };
    let payments = [
        paid(date!(2026 - 01 - 01), "15.49"),
        paid(date!(2026 - 02 - 01), "15.49"),
    ];
    let today = date!(2026 - 02 - 01);
    let dues = expects(s, &payments, None).dues(today, today);
    assert_eq!(standing(&s, &dues, today), Standing::Ended);
    let dues = expects(s, &payments[..1], None).dues(today, today);
    assert_eq!(standing(&s, &dues, today), Standing::Current);
}
