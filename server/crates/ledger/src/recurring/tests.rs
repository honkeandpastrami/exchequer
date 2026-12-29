use time::macros::date;

use super::*;

fn schedule(first: Date, rule: &str) -> Schedule {
    Schedule::new(first, rule.parse().unwrap(), None)
}

fn monthly(first: Date) -> Schedule {
    schedule(first, "FREQ=MONTHLY")
}

fn ending(s: &Schedule, ends: Date) -> Schedule {
    Schedule::new(s.first, s.rule.clone(), Some(ends))
}

fn from(from: Date, amount: &str) -> Expected {
    Expected {
        from,
        amount: amount.parse().unwrap(),
        paid: false,
    }
}

/// Set once, when it's first due.
fn set(s: &Schedule) -> [Expected; 1] {
    [from(s.first, "15.49")]
}

fn paid(date: Date, amount: &str) -> Payment {
    Payment {
        date,
        amount: amount.parse().unwrap(),
    }
}

fn expects<'a>(
    schedule: &'a Schedule,
    amounts: &'a [Expected],
    payments: &'a [Payment],
    known_to: Option<Date>,
) -> Expectation<'a> {
    Expectation {
        schedule,
        amounts,
        counted: None,
        payments,
        known_to,
    }
}

/// The first `n` dates of a rule from `first`.
fn dates(first: Date, rule: &str, n: usize) -> Vec<String> {
    let rule: Rule = rule.parse().unwrap();
    rule.check(first).unwrap();
    rule.dates(first).take(n).map(|d| d.to_string()).collect()
}

#[test]
fn rules_people_have() {
    let friday = date!(2027 - 01 - 01);
    for (rule, expected) in [
        (
            "FREQ=DAILY;INTERVAL=10",
            ["2027-01-01", "2027-01-11", "2027-01-21"],
        ),
        (
            "FREQ=WEEKLY;INTERVAL=2",
            ["2027-01-01", "2027-01-15", "2027-01-29"],
        ),
        (
            "FREQ=YEARLY;BYMONTH=2",
            ["2027-02-01", "2028-02-01", "2029-02-01"],
        ),
        (
            "FREQ=MONTHLY;INTERVAL=2;BYDAY=+1FR",
            ["2027-01-01", "2027-03-05", "2027-05-07"],
        ),
        (
            "FREQ=MONTHLY;BYMONTHDAY=15,-1",
            ["2027-01-15", "2027-01-31", "2027-02-15"],
        ),
        (
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            ["2027-01-29", "2027-02-26", "2027-03-31"],
        ),
        (
            "FREQ=YEARLY;BYMONTH=1,4,6,9;BYMONTHDAY=15",
            ["2027-01-15", "2027-04-15", "2027-06-15"],
        ),
    ] {
        assert_eq!(dates(friday, rule, 3), expected, "{rule}");
    }
}

#[test]
fn a_day_a_month_lacks_is_its_last() {
    let short = ["2026-01-31", "2026-02-28", "2026-03-31", "2026-04-30"];
    assert_eq!(dates(date!(2026 - 01 - 31), "FREQ=MONTHLY", 4), short);
    assert_eq!(
        dates(date!(2026 - 01 - 02), "FREQ=MONTHLY;BYMONTHDAY=31", 4),
        short
    );
    assert_eq!(
        dates(date!(2026 - 01 - 20), "FREQ=MONTHLY;BYMONTHDAY=15,30,31", 4),
        ["2026-01-30", "2026-01-31", "2026-02-15", "2026-02-28"]
    );
    assert_eq!(
        dates(date!(2024 - 02 - 29), "FREQ=YEARLY", 3),
        ["2024-02-29", "2025-02-28", "2026-02-28"]
    );
    assert_eq!(
        dates(
            date!(2026 - 01 - 31),
            "FREQ=YEARLY;BYMONTH=6,9;BYMONTHDAY=31",
            3
        ),
        ["2026-06-30", "2026-09-30", "2027-06-30"]
    );
}

#[test]
fn rules_that_are_not() {
    for bad in [
        "",
        "every month",
        "FREQ=HOURLY",
        "FREQ=MONTHLY;COUNT=3",
        "FREQ=MONTHLY;UNTIL=20270101T000000Z",
        "FREQ=WEEKLY;INTERVAL=0",
        "FREQ=WEEKLY;FREQ=DAILY",
    ] {
        assert!(bad.parse::<Rule>().is_err(), "{bad}");
    }
    for never in [
        "FREQ=MONTHLY;BYMONTHDAY=40",
        "FREQ=MONTHLY;BYDAY=MO;BYSETPOS=9",
        "FREQ=MONTHLY;BYDAY=XX",
    ] {
        let rule: Rule = never.parse().unwrap();
        assert!(rule.check(date!(2027 - 01 - 01)).is_err(), "{never}");
    }
}

#[test]
fn nothing_is_due_after_it_ends() {
    let s = ending(&monthly(date!(2026 - 01 - 01)), date!(2026 - 02 - 10));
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
fn a_new_price_is_expected_next_until_another_amount() {
    let s = monthly(date!(2026 - 01 - 01));
    let payments = [
        paid(date!(2026 - 01 - 01), "15.49"),
        paid(date!(2026 - 02 - 03), "17.99"),
    ];
    let expected = |amounts: &[Expected], counted: Option<Date>| -> Vec<String> {
        Expectation {
            counted,
            ..expects(&s, amounts, &payments, None)
        }
        .dues(date!(2026 - 02 - 10), date!(2026 - 04 - 30))
        .iter()
        .map(|d| d.expected.to_string())
        .collect()
    };
    let first = set(&s)[0];
    assert_eq!(
        expected(&[first], None),
        ["15.49", "15.49", "17.99", "17.99"]
    );
    // It has a line of its own, from the due date it paid.
    let all = expects(&s, &[first], &payments, None).amounts();
    let new = Expected {
        paid: true,
        ..from(date!(2026 - 02 - 01), "17.99")
    };
    assert_eq!(all, [first, new]);
    // Writing those down changes nothing.
    let counted = Some(date!(2026 - 02 - 01));
    assert_eq!(
        expected(&all, counted),
        ["15.49", "15.49", "17.99", "17.99"]
    );
    // Corrected, it holds from its date on, whatever was paid.
    let fixed = from(new.from, "17.00");
    assert_eq!(
        expected(&[first, fixed], counted),
        ["15.49", "17.00", "17.00", "17.00"]
    );
    // Without it, the one before carries on.
    assert_eq!(
        expected(&[first], counted),
        ["15.49", "15.49", "15.49", "15.49"]
    );
    // One set for later waits for its date.
    let april = from(date!(2026 - 03 - 15), "20.00");
    assert_eq!(
        expected(&[first, april], None),
        ["15.49", "15.49", "17.99", "20.00"]
    );
}

#[test]
fn how_it_repeats_is_told_from_its_payments() {
    let day = |d: Date, a: &str| paid(d, a);
    let salary: Vec<Payment> = (0..6)
        .map(|n| day(date!(2026 - 01 - 02) + Duration::days(14 * n), "3000.00"))
        .collect();
    let found = pattern(3, &salary);
    assert_eq!(found.rule.to_string(), "FREQ=WEEKLY;INTERVAL=2");
    assert_eq!((found.first, found.payments.len()), (salary[0].date, 6));

    // A day or two off, a new price, and something else at the same shop.
    let bills = [
        day(date!(2026 - 01 - 05), "15.49"),
        day(date!(2026 - 02 - 06), "15.49"),
        day(date!(2026 - 02 - 20), "210.00"),
        day(date!(2026 - 03 - 05), "17.99"),
        day(date!(2026 - 04 - 04), "17.99"),
    ];
    let found = pattern(4, &bills);
    assert_eq!(found.rule, Rule::monthly());
    assert_eq!(found.first, bills[0].date);
    assert_eq!(found.payments, [0, 1, 3, 4]);

    let once = pattern(0, &bills[..1]);
    assert_eq!((once.rule, once.payments), (Rule::monthly(), vec![0]));
}

#[test]
fn its_late_only_once_the_records_go_past_it() {
    let s = monthly(date!(2026 - 01 - 01));
    let payments = [paid(date!(2026 - 01 - 01), "15.49")];
    let today = date!(2026 - 02 - 20);
    let status = |known: Option<Date>| {
        let dues = expects(&s, &set(&s), &payments, known).dues(today, today);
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
    let dues = expects(&s, &set(&s), &one, known).dues(today, today);
    assert_eq!(standing(&s, &dues, today), Standing::LooksEnded);
    let again = [one[0], paid(date!(2026 - 04 - 01), "15.49")];
    let dues = expects(&s, &set(&s), &again, known).dues(today, today);
    assert_eq!(dues[1].status, Status::Skipped);
    assert_eq!(standing(&s, &dues, today), Standing::Current);
}

#[test]
fn it_ends_when_its_last_due_date_is_paid() {
    let s = ending(&monthly(date!(2026 - 01 - 01)), date!(2026 - 02 - 01));
    let payments = [
        paid(date!(2026 - 01 - 01), "15.49"),
        paid(date!(2026 - 02 - 01), "15.49"),
    ];
    let today = date!(2026 - 02 - 01);
    let dues = expects(&s, &set(&s), &payments, None).dues(today, today);
    assert_eq!(standing(&s, &dues, today), Standing::Ended);
    let dues = expects(&s, &set(&s), &payments[..1], None).dues(today, today);
    assert_eq!(standing(&s, &dues, today), Standing::Current);
}
