use std::collections::BTreeMap;

use external_calls::decision::Answer;
use rust_decimal::Decimal;
use suggest::{CONFIDENT, Example, Facts, Label, Labels, StatementKind};
use time::macros::date;

use super::*;

const ALEX: Uuid = Uuid::from_u128(1);
const HOUSEHOLD: Uuid = Uuid::from_u128(2);
const CARD: Uuid = Uuid::from_u128(10);
const CHECKING: Uuid = Uuid::from_u128(11);
const CLUB: Uuid = Uuid::from_u128(40);
const CAFE: Uuid = Uuid::from_u128(20);
const GROCER: Uuid = Uuid::from_u128(21);
const DINING: Uuid = Uuid::from_u128(30);
const GROCERIES: Uuid = Uuid::from_u128(31);
/// The built-in Cash.
const CASH: Uuid = Uuid::from_u128(22);
/// Your own counterparty called "Cash".
const CASH_SHOP: Uuid = Uuid::from_u128(23);

/// Answers each question with the option `pick` names (by question and
/// options), at 0.95, and keeps what it was asked.
struct Fake {
    pick: fn(&Question) -> Option<String>,
    fail: Option<fn() -> Error>,
    asked: Mutex<Vec<(serde_json::Value, Vec<Question>)>>,
}

impl Fake {
    fn new(pick: fn(&Question) -> Option<String>) -> Self {
        Self {
            pick,
            fail: None,
            asked: Mutex::default(),
        }
    }
}

impl Decide for Fake {
    fn deployment(&self) -> &str {
        "my-deployment"
    }

    fn decide(&self, state: &serde_json::Value, questions: &[Question]) -> Result<Decision, Error> {
        self.asked
            .lock()
            .unwrap()
            .push((state.clone(), questions.to_vec()));
        if let Some(f) = self.fail {
            return Err(f());
        }
        let mut answers = BTreeMap::new();
        for q in questions {
            let Some(choice) = (self.pick)(q) else {
                continue;
            };
            let probabilities = q
                .options
                .iter()
                .map(|(k, _)| (k.clone(), if *k == choice { 950 } else { 1 }))
                .collect();
            answers.insert(
                q.name.clone(),
                Answer {
                    choice,
                    probabilities,
                },
            );
        }
        Ok(Decision {
            model: "decision-model".into(),
            answers,
        })
    }
}

fn catalog() -> Catalog {
    Catalog {
        accounts: vec![
            AccountInfo {
                id: CARD,
                name: "Credit".into(),
                kind: "credit_card".into(),
                owner: ALEX,
                numbers: vec!["4321".into()],
                archived: false,
            },
            AccountInfo {
                id: CHECKING,
                name: "Checking".into(),
                kind: "checking".into(),
                owner: ALEX,
                numbers: vec![],
                archived: false,
            },
        ],
        counterparties: vec![
            (CAFE, "Corner Cafe".into()),
            (GROCER, "Green Grocer".into()),
            (CASH_SHOP, "Cash".into()),
        ],
        cash: Some(CASH),
        categories: vec![(DINING, "Dining".into()), (GROCERIES, "Groceries".into())],
        recurring: vec![(CLUB, "Coffee club".into())],
        parties: vec![
            PartyInfo {
                id: ALEX,
                name: "Alex".into(),
                kind: "person".into(),
            },
            PartyInfo {
                id: HOUSEHOLD,
                name: "Household".into(),
                kind: "household".into(),
            },
        ],
    }
}

fn history() -> History {
    let mut examples = Vec::new();
    for (i, (d, cp, cat, text, cents)) in [
        (
            date!(2026 - 01 - 03),
            CAFE,
            DINING,
            "SQ *CORNER CAFE 1234567890",
            -450,
        ),
        (
            date!(2026 - 02 - 03),
            CAFE,
            DINING,
            "SQ *CORNER CAFE 2234567890",
            -450,
        ),
        (
            date!(2026 - 02 - 10),
            GROCER,
            GROCERIES,
            "GREEN GROCER #12",
            -8000,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        examples.push(Example {
            transaction: Uuid::from_u128(100 + i as u128),
            account: CARD,
            date: d,
            amount: Decimal::new(cents, 2),
            description: text.into(),
            bank: None,
            raw: serde_json::Value::Null,
            labels: Labels {
                counterparty: Value::Id(cp),
                category: Value::Id(cat),
                purpose: (cat == GROCERIES).then_some(HOUSEHOLD).into(),
                recurring: Value::None,
            },
        });
    }
    History {
        accounts: vec![],
        examples,
        recurring: vec![],
        names: Vec::new(),
        corrections: Vec::new(),
    }
}

/// The local level's evidence: every example, latest first.
struct Evidence(Vec<Uuid>);

impl Suggester for Evidence {
    fn identity(&self) -> &Identity {
        unimplemented!()
    }
    fn labels(&self, rows: &[Row]) -> Vec<Proposal> {
        vec![Proposal::default(); rows.len()]
    }
    fn account(&self, _: &Statement) -> Option<Guess<Uuid>> {
        None
    }
    fn similar(&self, _: &Row, n: usize) -> Vec<Uuid> {
        self.0.iter().take(n).copied().collect()
    }
}

fn level(fake: Arc<Fake>) -> Level {
    let evidence = Evidence(vec![Uuid::from_u128(101), Uuid::from_u128(100)]);
    Remote::new(fake, 2).level(
        &history(),
        &catalog(),
        Some(Arc::new(evidence)),
        params::IN_USE,
    )
}

fn row(description: &str, facts: Facts) -> Row {
    Row {
        account: Some(CARD),
        date: date!(2026 - 03 - 03),
        amount: Decimal::new(-450, 2),
        description: description.into(),
        bank: None,
        raw: serde_json::json!({ "Type": "Sale", "Card Member": "ALEX", "Reference": "998877665544" }),
        facts,
        transfer_candidates: Vec::new(),
        due: Vec::new(),
        duplicates: None,
    }
}

fn pick(q: &Question) -> Option<String> {
    Some(
        match q.name.as_str() {
            "counterparty" => "Corner Cafe",
            "category" => "Dining",
            "purpose" => "Alex",
            _ => "Alex · Credit",
        }
        .into(),
    )
}

#[test]
fn open_labels_are_asked_and_answers_are_ledger_values() {
    let fake = Arc::new(Fake::new(pick));
    let l = level(fake.clone());
    let p = &l.labels(&[row("SQ *CORNER CAFE 3234567890", Facts::default())])[0];
    let cp = p.counterparty.as_ref().unwrap();
    assert_eq!(
        (cp.value, cp.confidence, cp.reason.as_str()),
        (Value::Id(CAFE), 950, "decision-model: 0.95")
    );
    assert!(cp.confidence >= CONFIDENT);
    assert_eq!(p.category.as_ref().unwrap().value, Value::Id(DINING));
    assert_eq!(p.purpose.as_ref().unwrap().value, Value::Id(ALEX));
    let i = l.identity();
    assert_eq!(
        (i.kind, i.name.as_str(), i.version.as_str()),
        (
            Kind::Remote,
            "decision-model",
            format!("q{}", params::IN_USE).as_str()
        )
    );
    assert_eq!(i.details["deployment"], "my-deployment");

    let asked = fake.asked.lock().unwrap();
    let (state, questions) = &asked[0];
    let names: Vec<&str> = questions.iter().map(|q| q.name.as_str()).collect();
    assert_eq!(names, ["counterparty", "category", "purpose"]);
    // Counterparty candidates come from the evidence; no answer is forced.
    let keys = |q: &Question| -> Vec<String> {
        let mut k: Vec<String> = q.options.iter().map(|o| o.0.clone()).collect();
        k.sort();
        k
    };
    assert_eq!(
        keys(&questions[0]),
        ["(cannot tell)", "(none of these)", "Corner Cafe"]
    );
    assert_eq!(keys(&questions[2]), ["(cannot tell)", "Alex", "Household"]);
    let t = &state["transaction"];
    assert_eq!(
        (
            &t["description"],
            &t["amount"],
            &t["direction"],
            &t["weekday"]
        ),
        (
            &serde_json::json!("CORNER CAFE #"),
            &serde_json::json!("4.50"),
            &serde_json::json!("out of the account"),
            &serde_json::json!("Tuesday")
        )
    );
    assert_eq!(t["bank_fields"], serde_json::json!({ "Type": "Sale" }));
    assert_eq!(
        t["recurs"],
        "the same amount, with similar text, in 2 of the last 6 months"
    );
    assert_eq!(state["account"]["name"], "Alex · Credit");
    assert_eq!(
        state["similar_past_transactions"][0]["counterparty"],
        "Corner Cafe"
    );
    // No identifier is ever sent: long digit runs are masked everywhere.
    let all = format!("{asked:?}");
    for digits in ["12345", "22345", "998877", "ALEX"] {
        assert!(!all.contains(digits), "{digits} in {all}");
    }
}

#[test]
fn a_potential_transfer_match_is_an_option() {
    let fake = Arc::new(Fake::new(|q| {
        (q.name == "counterparty").then(|| "(your account) Alex · Checking".to_owned())
    }));
    let l = level(fake.clone());
    let mut r = row("ONLINE PAYMENT THANK YOU", Facts::default());
    r.amount = Decimal::new(30_000, 2);
    r.transfer_candidates = vec![suggest::Candidate {
        account: CHECKING,
        date: date!(2026 - 03 - 02),
    }];
    let p = &l.labels(&[r])[0];
    assert_eq!(
        p.counterparty.as_ref().map(|g| g.value),
        Some(Value::Account(CHECKING))
    );
    let asked = fake.asked.lock().unwrap();
    let (state, questions) = &asked[0];
    let option = &questions[0]
        .options
        .iter()
        .find(|o| o.0 == "(your account) Alex · Checking")
        .unwrap()
        .1;
    assert!(option.contains("same amount the other way"), "{option}");
    assert_eq!(
        state["transaction"]["same_amount_the_other_way_in"][0]["account"],
        "Alex · Checking"
    );
}

#[test]
fn what_is_due_is_one_more_question() {
    let club = |q: &Question| (q.name == "recurring").then(|| "Coffee club".to_owned());
    let none = |q: &Question| (q.name == "recurring").then(|| "(none of these)".to_owned());
    let mut h = history();
    h.examples[1].labels.recurring = Value::Id(CLUB);
    let mut r = row("CORNER CAFE", Facts::default());
    r.due = vec![suggest::Due {
        recurring: CLUB,
        date: date!(2026 - 03 - 01),
        expected: Decimal::new(500, 2),
    }];
    let answer = |fake: &Arc<Fake>| {
        let evidence = Evidence(vec![Uuid::from_u128(101)]);
        let l = Remote::new(fake.clone(), 2).level(
            &h,
            &catalog(),
            Some(Arc::new(evidence)),
            params::IN_USE,
        );
        let p = l.labels(std::slice::from_ref(&r)).remove(0);
        p.recurring.map(|g| g.value)
    };
    // That it pays none is an answer.
    assert_eq!(answer(&Arc::new(Fake::new(none))), Some(Value::None));
    let fake = Arc::new(Fake::new(club));
    assert_eq!(answer(&fake), Some(Value::Id(CLUB)));

    let asked = fake.asked.lock().unwrap();
    // In the row's one request.
    let (state, questions) = &asked[0];
    assert_eq!(questions.len(), 4);
    let club = questions[3].options.iter().find(|o| o.0 == "Coffee club");
    assert_eq!(
        club.unwrap().1,
        "due 2026-03-01; 5.00 expected; recent bank text “CORNER CAFE #”; usual counterparties \
         Corner Cafe 100%; usual amount 4.50; 1 times in the past year"
    );
    assert_eq!(
        state["similar_past_transactions"][0]["recurring"],
        "Coffee club"
    );
}

/// The built-in Cash is an option apart from a counterparty called "Cash".
#[test]
fn cash_is_named_apart() {
    let fake = Arc::new(Fake::new(|q| {
        (q.name == "counterparty").then(|| "(cash withdrawn or deposited)".to_owned())
    }));
    let example = |n: u128, counterparty| Example {
        transaction: Uuid::from_u128(n),
        account: CARD,
        date: date!(2026 - 02 - 03),
        amount: Decimal::new(-10_000, 2),
        description: "ATM WITHDRAWAL".into(),
        bank: None,
        raw: serde_json::Value::Null,
        labels: Labels {
            counterparty: Value::Id(counterparty),
            category: Value::Id(DINING),
            purpose: Value::Id(ALEX),
            recurring: Value::None,
        },
    };
    let history = History {
        accounts: vec![],
        examples: vec![example(200, CASH), example(201, CASH_SHOP)],
        recurring: vec![],
        names: Vec::new(),
        corrections: Vec::new(),
    };
    let evidence = Evidence(vec![Uuid::from_u128(200), Uuid::from_u128(201)]);
    let l = Remote::new(fake.clone(), 2).level(
        &history,
        &catalog(),
        Some(Arc::new(evidence)),
        params::IN_USE,
    );
    let p = &l.labels(&[row("ATM WITHDRAWAL", Facts::default())])[0];
    assert_eq!(
        p.counterparty.as_ref().map(|g| g.value),
        Some(Value::Id(CASH))
    );
    let asked = fake.asked.lock().unwrap();
    let mut options: Vec<&str> = asked[0].1[0].options.iter().map(|o| o.0.as_str()).collect();
    options.sort_unstable();
    assert_eq!(
        options,
        [
            "(cannot tell)",
            "(cash withdrawn or deposited)",
            "(none of these)",
            "Cash"
        ]
    );
}

#[test]
fn settled_labels_are_facts_not_questions() {
    let fake = Arc::new(Fake::new(pick));
    let l = level(fake.clone());
    let mut facts = Facts::default();
    facts.set(Label::Counterparty, Value::Id(CAFE));
    facts.set(Label::Purpose, Value::Id(HOUSEHOLD));
    let p = &l.labels(&[row("CORNER CAFE", facts)])[0];
    assert!(p.counterparty.is_none() && p.purpose.is_none());
    assert_eq!(p.category.as_ref().unwrap().value, Value::Id(DINING));
    let asked = fake.asked.lock().unwrap();
    assert_eq!(asked[0].1.len(), 1);
    assert_eq!(
        asked[0].0["already_known"],
        serde_json::json!({ "counterparty": "Corner Cafe", "purpose": "Household" })
    );
    // Nothing open: nothing asked.
    drop(asked);
    facts.set(Label::Category, Value::None);
    l.labels(&[row("CORNER CAFE", facts)]);
    assert_eq!(fake.asked.lock().unwrap().len(), 1);
}

#[test]
fn no_answer_is_no_guess() {
    let l = level(Arc::new(Fake::new(|q| {
        Some(match q.name.as_str() {
            "counterparty" => "(none of these)".into(),
            "category" => "(cannot tell)".into(),
            _ => "Somebody we never offered".into(),
        })
    })));
    assert_eq!(
        l.labels(&[row("CORNER CAFE", Facts::default())]),
        vec![Proposal::default()]
    );
}

#[test]
fn a_refusal_skips_the_row_and_a_failure_stops_asking() {
    let mut fake = Fake::new(pick);
    fake.fail = Some(|| Error::Refused {
        status: 400,
        code: Some("content_filter".into()),
    });
    let fake = Arc::new(fake);
    let rows = vec![row("CORNER CAFE", Facts::default()); 3];
    let out = level(fake.clone()).labels(&rows);
    assert_eq!(out, vec![Proposal::default(); 3]);
    assert_eq!(fake.asked.lock().unwrap().len(), 3);

    let mut fake = Fake::new(pick);
    fake.fail = Some(|| Error::Status {
        status: 401,
        code: None,
    });
    let fake = Arc::new(fake);
    let l = Remote::new(fake.clone(), 1).level(&history(), &catalog(), None, params::IN_USE);
    assert_eq!(l.labels(&rows), vec![Proposal::default(); 3]);
    assert_eq!(fake.asked.lock().unwrap().len(), 1);
    // Never answered: the identity is the deployment's.
    assert_eq!(l.identity().name, "my-deployment");
}

#[test]
fn options_are_shuffled_the_same_way_for_the_same_row() {
    let fake = Arc::new(Fake::new(pick));
    let l = level(fake.clone());
    let a = row("CORNER CAFE", Facts::default());
    l.labels(&[a.clone(), a]);
    let asked = fake.asked.lock().unwrap();
    assert_eq!(asked[0].1, asked[1].1);
    let mut items: Vec<u32> = (0..20).collect();
    context_shuffle(&mut items, "x");
    assert_ne!(items, (0..20).collect::<Vec<_>>());
}

fn context_shuffle(items: &mut [u32], seed: &str) {
    let c = Catalog {
        categories: items
            .iter()
            .map(|i| (Uuid::from_u128(u128::from(*i) + 1000), i.to_string()))
            .collect(),
        ..Catalog::default()
    };
    let ctx = context::Context::new(&History::default(), &c, params::IN_USE);
    let (_, asked) = ctx.row(
        &Row {
            account: None,
            date: date!(2026 - 03 - 03),
            amount: Decimal::ONE,
            description: seed.into(),
            bank: None,
            raw: serde_json::Value::Null,
            facts: Facts::default(),
            transfer_candidates: Vec::new(),
            due: Vec::new(),
            duplicates: None,
        },
        &context::Evidence::default(),
    );
    let order: Vec<u32> = asked
        .iter()
        .find(|(l, _)| *l == Label::Category)
        .unwrap()
        .1
        .question
        .options
        .iter()
        .filter_map(|o| o.0.parse().ok())
        .collect();
    items.copy_from_slice(&order);
}

#[test]
fn a_statement_is_asked_its_account() {
    let fake = Arc::new(Fake::new(pick));
    let l = level(fake.clone());
    let s = Statement {
        file_name: Some("activity-12345678.csv".into()),
        number: Some("4321".into()),
        kind: Some(StatementKind::CreditCard),
        rows: vec![row("SQ *CORNER CAFE 3234567890", Facts::default())],
    };
    let g = l.account(&s).unwrap();
    assert_eq!((g.value, g.confidence), (CARD, 950));
    let asked = fake.asked.lock().unwrap();
    let (state, questions) = &asked[0];
    // A credit card statement: only the card is offered.
    let keys: Vec<&str> = questions[0].options.iter().map(|o| o.0.as_str()).collect();
    assert!(keys.contains(&"Alex · Credit") && !keys.contains(&"Alex · Checking"));
    let card = &questions[0]
        .options
        .iter()
        .find(|o| o.0 == "Alex · Credit")
        .unwrap()
        .1;
    assert!(card.contains("numbers ending 4321"), "{card}");
    assert_eq!(state["statement"]["file_name"], "activity-#.csv");
    assert_eq!(state["statement"]["account_number_ending"], "4321");
}

#[test]
fn the_templates_parse() {
    // Loading the labels parses every template.
    assert_eq!(prompts::LABELS.cannot_tell, "(cannot tell)");
}

/// The local level's evidence, with what it finds likeliest.
struct Likeliest(Vec<(Label, Vec<(Value, u16)>)>);

impl Suggester for Likeliest {
    fn identity(&self) -> &Identity {
        unimplemented!()
    }
    fn labels(&self, rows: &[Row]) -> Vec<Proposal> {
        vec![Proposal::default(); rows.len()]
    }
    fn account(&self, _: &Statement) -> Option<Guess<Uuid>> {
        None
    }
    fn likeliest(&self, _: &Row, _: usize) -> Vec<(Label, Vec<(Value, u16)>)> {
        self.0.clone()
    }
}

#[test]
fn past_mistakes_and_the_likeliest_values_are_shown() {
    let mut h = history();
    // The cafe sells groceries too, once suggested as dining by both levels.
    // What was suggested then no longer exists for the other.
    h.examples[1].labels.category = Value::Id(GROCERIES);
    h.examples[1].amount = Decimal::new(-4187, 2);
    let wrong = |label, wrong| suggest::Correction {
        transaction: h.examples[1].transaction,
        label,
        wrong,
    };
    h.corrections = vec![
        wrong(Label::Category, Value::Id(DINING)),
        wrong(Label::Category, Value::Id(DINING)),
        wrong(Label::Purpose, Value::Id(Uuid::from_u128(999))),
    ];
    let fake = Arc::new(Fake::new(pick));
    let evidence = Likeliest(vec![
        (Label::Counterparty, vec![(Value::Id(CAFE), 960)]),
        (
            Label::Category,
            vec![(Value::Id(DINING), 584), (Value::Id(GROCERIES), 352)],
        ),
    ]);
    let evidence: Arc<dyn Suggester> = Arc::new(evidence);
    for version in QUESTIONS {
        let l = Remote::new(fake.clone(), 1).level(&h, &catalog(), Some(evidence.clone()), version);
        l.labels(&[Row {
            bank: Some("THE BANK'S OWN".into()),
            ..row("CAFE CORNER NEW TEXT", Facts::default())
        }]);
    }

    let asked = fake.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    // Version 4 shows none of it.
    let v4 = serde_json::to_string(&asked[0].0).unwrap();
    for new in ["local_ai", "this_merchant", "corrections", "BANK"] {
        assert!(!v4.contains(new), "{v4}");
    }
    let mut v4 = asked[0].1.iter().flat_map(|q| &q.options);
    assert!(v4.all(|o| !o.1.contains("mistaken")));
    let (state, questions) = &asked[1];
    assert_eq!(
        state["local_ai"],
        serde_json::json!({
            "counterparty": ["Corner Cafe 96%"],
            "category": ["Dining 58%", "Groceries 35%"],
        })
    );
    assert_eq!(
        state["this_merchant"],
        serde_json::json!({
            "counterparty": ["Corner Cafe 2 times, usually 4.50 to 41.87"],
            "category": [
                "Dining 1 times, usually 4.50",
                "Groceries 1 times, usually 41.87",
            ],
            "purpose": ["(no purpose) 2 times, usually 4.50 to 41.87"],
        })
    );
    assert_eq!(
        state["corrections"],
        serde_json::json!(["CORNER CAFE #, 41.87: category is Groceries, not Dining"])
    );
    // The likeliest counterparty is an option, though no text is alike.
    assert!(questions[0].options.iter().any(|o| o.0 == "Corner Cafe"));
    let option = |name: &str| {
        let o = questions[1].options.iter().find(|o| o.0 == name);
        o.unwrap().1.clone()
    };
    assert!(
        option("Groceries").ends_with("; mistaken for Dining 1 times: Corner Cafe, 41.87"),
        "{}",
        option("Groceries")
    );
    assert!(!option("Dining").contains("mistaken"));
    assert!(
        questions[1]
            .instructions
            .contains("\"corrections\" are past wrong answers")
    );
}

#[test]
fn the_questions_in_use_exist() {
    assert!(QUESTIONS.contains(&params::IN_USE));
}
