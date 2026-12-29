use suggest::{Account, CONFIDENT, Example, Labels};
use time::macros::date;

use super::*;

const HOUSEHOLD: Uuid = Uuid::from_u128(100);
const CHECKING: Uuid = Uuid::from_u128(1);
const CARD: Uuid = Uuid::from_u128(2);
const CAFE: Uuid = Uuid::from_u128(10);
const STORE: Uuid = Uuid::from_u128(11);
const DINING: Uuid = Uuid::from_u128(20);
const GROCERIES: Uuid = Uuid::from_u128(21);
const SHOPPING: Uuid = Uuid::from_u128(22);

/// Two years of a fictional household. One store's small purchases are
/// groceries and its large ones shopping, with the same text.
fn history() -> History {
    let mut examples = Vec::new();
    let mut day = date!(2024 - 01 - 01);
    let mut n = 0u128;
    while day < date!(2026 - 01 - 01) {
        let i = i64::try_from(n).unwrap();
        let (text, amount, to, category) = match n % 4 {
            0 => ("SQ *CORNER CAFE", -450 - i % 200, CAFE, DINING),
            2 => ("BIG STORE", -12_000 - i * 37 % 9000, STORE, SHOPPING),
            _ => ("BIG STORE", -1500 - i * 37 % 3000, STORE, GROCERIES),
        };
        examples.push(Example {
            transaction: Uuid::from_u128(1000 + n),
            account: CARD,
            date: day,
            amount: Decimal::new(amount, 2),
            description: "edited since".to_owned(),
            raw: serde_json::Value::Null,
            bank: Some(format!("{text} #{:03}", i * 7 % 900)),
            labels: Labels {
                counterparty: Value::Id(to),
                category: Value::Id(category),
                purpose: Value::Id(HOUSEHOLD),
                recurring: Value::None,
            },
        });
        n += 1;
        day = day.next_day().unwrap();
    }
    History {
        accounts: [CHECKING, CARD]
            .map(|id| Account {
                id,
                kind: "checking".to_owned(),
                owner: HOUSEHOLD,
                liquid: true,
                archived: false,
            })
            .into(),
        examples,
        recurring: Vec::new(),
        corrections: Vec::new(),
        names: vec![
            (CAFE, "Corner Cafe".to_owned()),
            (STORE, "Big Store".to_owned()),
        ],
    }
}

fn row(amount: i64, text: &str) -> Row {
    Row {
        account: Some(CARD),
        date: date!(2026 - 01 - 05),
        amount: Decimal::new(amount, 2),
        description: text.to_owned(),
        bank: None,
        raw: serde_json::Value::Null,
        facts: Facts::default(),
        transfer_candidates: Vec::new(),
        due: Vec::new(),
        duplicates: None,
    }
}

#[test]
fn the_amount_tells_one_stores_purchases_apart() {
    let h = history();
    let learned = Ranked.learn(&h);
    let m = Ranked.train(&h, learned.as_ref());
    let p = m.labels(&[row(-2100, "BIG STORE #555"), row(-15_500, "BIG STORE #555")]);
    for (p, category) in p.iter().zip([GROCERIES, SHOPPING]) {
        let c = p.category.as_ref().unwrap();
        assert_eq!(c.value, Value::Id(category));
        assert!(c.confidence >= CONFIDENT, "{c:?}");
        assert_eq!(p.counterparty.as_ref().unwrap().value, Value::Id(STORE));
    }
}

#[test]
fn what_it_learned_can_be_stored() {
    let h = history();
    let learned = Ranked.learn(&h).unwrap();
    assert_eq!(learned["snapshot"], h.snapshot());
    let stored = serde_json::from_str(&learned.to_string()).unwrap();
    let rows = [
        row(-2100, "BIG STORE #555"),
        row(-500, "SQ *CORNER CAFE #9"),
    ];
    assert_eq!(
        Ranked.train(&h, Some(&learned)).labels(&rows),
        Ranked.train(&h, Some(&stored)).labels(&rows)
    );
}

#[test]
fn a_counterparty_named_in_a_new_text_is_found() {
    let h = history();
    let m = Model::new(&Ranked, &h, None);
    let r = row(-777, "PAYPAL INST XFER 99817 CORNER CAFE WEB ID 4412");
    assert!(m.retrieved(&r, Label::Counterparty, Value::Id(CAFE)));
}

#[test]
fn a_short_history_is_voted_on() {
    let mut h = history();
    h.examples.truncate(LEAST_ROWS - 1);
    assert_eq!(Ranked.learn(&h), None);
    // Lexical's vote, though it compares the bank's texts here.
    let mut same = h.clone();
    for e in &mut same.examples {
        e.description = e.bank.take().unwrap();
    }
    let rows = [row(-500, "SQ *CORNER CAFE #9")];
    assert_eq!(
        Ranked.train(&h, None).labels(&rows),
        crate::lexical::LexicalKnn.train(&same, None).labels(&rows)
    );
}

#[test]
fn the_likeliest_values_are_ranked() {
    let h = history();
    let m = Ranked.train(&h, Ranked.learn(&h).as_ref());
    let mut r = row(-2100, "BIG STORE #555");
    r.facts.set(Label::Purpose, Value::Id(HOUSEHOLD));
    let all = m.likeliest(&r, 2);
    let labels: Vec<Label> = all.iter().map(|o| o.0).collect();
    // Nothing is due, and the purpose is settled.
    assert_eq!(
        labels,
        [Label::Counterparty, Label::Category, Label::Recurring]
    );
    let categories = &all[1].1;
    assert_eq!(categories.len(), 2);
    assert_eq!(categories[0].0, Value::Id(GROCERIES));
    assert!(categories[0].1 > categories[1].1);
}
