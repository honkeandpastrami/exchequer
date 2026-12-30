//! Remote AI in the stack, with a stand-in for the
//! decision model: what it's asked on upload, what its answers become, and
//! the backtest with it. Needs `just db-up`.

use crate::common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use common::household::H;
use common::{Response, call};
use external_calls::decision::{Answer, Decide, Decision, Error, Question};
use serde_json::{Value, json};
use sqlx::PgPool;
use suggest_remote_ai::params::IN_USE;

use crate::staging::Set;

/// Picks a fixed option per question when offered, at 0.95, and keeps what
/// it was asked.
#[derive(Default)]
pub struct Fake {
    asked: Mutex<Vec<(Value, Vec<Question>)>>,
    /// Answers at 0.6 instead.
    unsure: bool,
    /// No answer comes while it's locked.
    pub gate: tokio::sync::Mutex<()>,
}

impl Fake {
    /// The rows it was asked about since the last time this was called.
    fn rows(&self) -> Vec<String> {
        let mut rows: Vec<String> = std::mem::take(&mut *self.asked.lock().unwrap())
            .iter()
            .map(|(state, _)| {
                state["transaction"]["description"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{state}"))
                    .to_owned()
            })
            .collect();
        rows.sort();
        rows
    }
}

impl Decide for Fake {
    fn deployment(&self) -> &str {
        "test-deployment"
    }

    fn decide(&self, state: &Value, questions: &[Question]) -> Result<Decision, Error> {
        self.asked
            .lock()
            .unwrap()
            .push((state.clone(), questions.to_vec()));
        drop(self.gate.blocking_lock());
        let sure = if self.unsure { 600 } else { 950 };
        let mut answers = BTreeMap::new();
        for q in questions {
            let want = match q.name.as_str() {
                "counterparty" => "Store",
                "category" => "Shopping",
                "purpose" => "Household",
                "recurring" => "Video",
                _ => "Alex · Alex Credit",
            };
            if q.options.iter().any(|o| o.0 == want) {
                answers.insert(
                    q.name.clone(),
                    Answer {
                        choice: want.into(),
                        probabilities: [(want.to_owned(), sure)].into(),
                    },
                );
            }
        }
        Ok(Decision {
            model: "decision-model".into(),
            answers,
        })
    }
}

pub fn with_remote(fake: &Arc<Fake>) -> api::Suggestions {
    api::Suggestions::default().with_remote(Some(Arc::new(suggest_remote_ai::Remote::new(
        fake.clone(),
        2,
    ))))
}

async fn spend(pool: &PgPool, h: &H, date: &str, description: &str) {
    let r = h
        .send(
            pool,
            "POST",
            "/api/v1/transactions",
            Some(
                json!({ "date": date, "description": description, "splits": [{
                "from": h.leg(h.acct(&h.alex_credit), "4.50"),
                "to": h.leg(("counterparty_id", &h.store), "4.50"), "purpose_id": h.alex, "category_id": h.shopping }] }),
            ),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn remote_ai_answers_what_local_ai_leaves_unsure(pool: PgPool) {
    let h = H::new(&pool).await;
    spend(&pool, &h, "2026-02-01", "CORNER CAFE 1111").await;
    spend(&pool, &h, "2026-02-08", "CORNER CAFE 2222").await;
    let fake = Arc::new(Fake::default());

    // A card number in the bank's text: never sent.
    let csv = "Date,Description,Amount\n03/01/2026,CORNER CAFE 4111111111111111,-4.50\n";
    let r = call(&pool, "POST", "/api/v1/staging/files?file_name=card.csv")
        .token(&h.t)
        .bytes(csv.as_bytes().to_vec())
        .suggestions(with_remote(&fake))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let s = &r.body["statements"][0];
    let by = &s["suggested_account"]["suggester"];
    assert_eq!(
        (
            &s["account_id"],
            &by["kind"],
            &by["name"],
            &by["version"],
            &s["suggested_account"]["reason"]
        ),
        (
            &json!(h.alex_credit),
            &json!("remote"),
            &json!("decision-model"),
            &json!(format!("q{IN_USE}")),
            &json!("decision-model: 0.95")
        ),
        "{s}"
    );

    let rows: Response = h
        .send(
            &pool,
            "GET",
            &format!("/api/v1/staging/{}/rows", r.id()),
            None,
        )
        .await;
    let row = &rows.body["items"][0];
    assert_eq!(
        (
            &row["counterparty_id"],
            &row["category_id"],
            &row["purpose_id"],
            &row["missing"]
        ),
        (
            &json!(h.store),
            &json!(h.shopping),
            &json!(h.household),
            &json!([])
        ),
        "{row}"
    );
    let kinds: Vec<&Value> = row["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["suggester"]["kind"])
        .collect();
    assert_eq!(kinds, [&json!("remote"); 3]);

    let asked = fake.asked.lock().unwrap();
    // The account, then the row's three labels.
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].1[0].name, "account");
    let (state, questions) = &asked[1];
    assert_eq!(state["account"]["name"], "Alex · Alex Credit");
    assert_eq!(
        state["similar_past_transactions"][0]["counterparty"],
        "Store"
    );
    assert_eq!(questions.len(), 3);
    let sent = format!("{asked:?}");
    assert!(!sent.contains("41111"), "{sent}");
}

/// The evaluation asked for, once it ended.
async fn evaluate(pool: &PgPool, h: &H, fake: &Arc<Fake>, body: Value) -> Value {
    let path = "/api/v1/suggesters/evaluations";
    let r = call(pool, "POST", path)
        .token(&h.t)
        .suggestions(with_remote(fake))
        .json(body)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    for _ in 0..200 {
        let r = h.send(pool, "GET", path, None).await;
        if r.body["items"][0]["state"] != "running" {
            return r.body["items"][0].clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("it's still running");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn remote_ai_is_shown_what_was_corrected(pool: PgPool) {
    let h = H::new(&pool).await;
    spend(&pool, &h, "2026-02-01", "CORNER CAFE").await;
    spend(&pool, &h, "2026-02-08", "CORNER CAFE").await;
    let fake = Arc::new(Fake::default());
    let upload = async |csv: &'static str| {
        let r = call(
            &pool,
            "POST",
            format!("/api/v1/staging/files?account_id={}", h.alex_credit),
        )
        .token(&h.t)
        .bytes(csv.as_bytes().to_vec())
        .suggestions(with_remote(&fake))
        .send()
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        r
    };
    // Remote AI says it's for the household; it's Alex's.
    let r = upload("Date,Description,Amount\n03/01/2026,CORNER CAFE,-4.50\n").await;
    let path = format!("/api/v1/staging/{}", r.id());
    let r = call(&pool, "PATCH", format!("{path}/rows/0/0"))
        .token(&h.t)
        .if_match(&r.etag())
        .json(json!({ "purpose_id": h.alex }))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = call(&pool, "POST", format!("{path}/commit"))
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    spend(&pool, &h, "2026-04-09", "CORNER CAFE").await;
    spend(&pool, &h, "2026-05-01", "CORNER CAFE").await;
    fake.asked.lock().unwrap().clear();
    let e = evaluate(
        &pool,
        &h,
        &fake,
        json!({ "months": 1, "remote": true, "local": [] }),
    )
    .await;
    assert_eq!(e["state"], json!("done"), "{e}");
    let asked = fake.asked.lock().unwrap();
    let corrections: Vec<&Value> = asked
        .iter()
        .filter_map(|(state, _)| state.get("corrections"))
        .collect();
    // From version 5 on.
    assert_eq!(
        corrections,
        [&json!([
            "CORNER CAFE, 4.50: purpose is Alex, not Household"
        ])]
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_evaluation_asks_remote_ai_only_if_told_to(pool: PgPool) {
    let h = H::new(&pool).await;
    for day in ["2026-02-01", "2026-03-01", "2026-04-01"] {
        spend(&pool, &h, day, "CORNER CAFE").await;
    }
    let fake = Arc::new(Fake::default());
    let evaluate = async |remote: bool| {
        evaluate(
            &pool,
            &h,
            &fake,
            json!({ "months": 1, "remote": remote, "local": [], "questions": [] }),
        )
        .await
    };

    // The account, then the row's labels.
    let e = evaluate(false).await;
    assert_eq!(e["result"]["requests"], json!(2), "{e}");
    assert!(fake.asked.lock().unwrap().is_empty());

    let e = evaluate(true).await;
    assert_eq!(fake.asked.lock().unwrap().len(), 2);
    let versions = e["result"]["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 1, "{e}");
    let v = &versions[0];
    assert_eq!(
        (&v["local"], &v["questions"], &v["in_use"]),
        (
            &json!(suggest_local_ai::params::IN_USE),
            &json!(IN_USE),
            &json!(true)
        )
    );
    // Remote AI says the store, which it was.
    let counterparty = &v["labels"][0];
    assert_eq!(
        (&counterparty["right"], &counterparty["sure"]),
        (&json!(1), &json!(1))
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn remote_ai_is_asked_what_a_row_pays_only_of_what_is_due(pool: PgPool) {
    let h = H::new(&pool).await;
    let item = json!({
        "name": "Video", "kind": "expense", "commodity_id": h.usd, "amount": "15.49",
        "rule": "FREQ=MONTHLY", "first_due": "2026-02-01", "counterparty_id": h.store,
    });
    let r = h.send(&pool, "POST", "/api/v1/recurring", Some(item)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let fake = Arc::new(Fake::default());
    // The second is a refund.
    let csv = "Date,Description,Amount\n02/01/2026,STORE VIDEO SVC,-16.49\n\
               02/15/2026,STORE VIDEO SVC,16.49\n";
    let q = format!("account_id={}", h.alex_credit);
    let up = call(&pool, "POST", format!("/api/v1/staging/files?{q}"))
        .token(&h.t)
        .bytes(csv.as_bytes().to_vec())
        .suggestions(with_remote(&fake))
        .send()
        .await;
    assert_eq!(up.status, StatusCode::CREATED, "{}", up.body);
    let asked: Vec<Question> = {
        let all = fake.asked.lock().unwrap();
        let all = all.iter().flat_map(|(_, q)| q.clone());
        all.filter(|q| q.name == "recurring").collect()
    };
    assert_eq!(asked.len(), 1);
    let video = asked[0].options.iter().find(|o| o.0 == "Video").unwrap();
    assert_eq!(
        video.1,
        "due 2026-02-01; 15.49 expected; not paid in the past year"
    );
    let path = format!("/api/v1/staging/{}/rows", up.id());
    let rows = h.send(&pool, "GET", &path, None).await;
    let rows = rows.body["items"].as_array().unwrap();
    assert_eq!(rows[0]["recurring_id"], r.body["id"], "{}", rows[0]);
    assert_eq!(rows[1].get("recurring_id"), None);
}

/// A set of bank rows in Alex's credit card, one a day, each for another
/// amount.
async fn file<'a>(pool: &'a PgPool, h: &'a H, s: &api::Suggestions, rows: &[&str]) -> Set<'a> {
    let lines: String = (1..)
        .zip(rows)
        .map(|(day, r)| {
            let cents: u32 = r.bytes().map(u32::from).sum();
            format!("03/{day:02}/2026,{r},-{}.{:02}\n", cents / 100, cents % 100)
        })
        .collect();
    let path = format!("/api/v1/staging/files?account_id={}", h.alex_credit);
    let r = call(pool, "POST", path)
        .token(&h.t)
        .bytes(format!("Date,Description,Amount\n{lines}").into_bytes())
        .suggestions(s.clone())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let path = format!("/api/v1/staging/{}", r.id());
    Set { pool, h, path }
}

async fn row(set: &Set<'_>, position: usize) -> Value {
    let path = format!("{}/rows", set.path);
    let r = set.h.send(set.pool, "GET", &path, None).await;
    r.body["items"][position].clone()
}

/// Sets what a file's only row is, so that it says something new, and commits
/// it.
async fn commit_as<'a>(set: &'a Set<'_>, s: &api::Suggestions, category: &str) -> common::Call<'a> {
    let h = set.h;
    let to = json!({ "counterparty_id": h.store, "category_id": category, "purpose_id": h.alex });
    let r = set.send("PATCH", "/rows/0/0", to).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    call(set.pool, "POST", format!("{}/commit", set.path))
        .token(&h.t)
        .if_match(&set.get().await.etag())
        .suggestions(s.clone())
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn after_a_commit_remote_ai_is_asked_only_what_it_could_change(pool: PgPool) {
    let h = H::new(&pool).await;
    spend(&pool, &h, "2026-02-01", "CORNER CAFE").await;
    let fake = Arc::new(Fake {
        unsure: true,
        ..Fake::default()
    });
    let s = with_remote(&fake);
    let set = file(
        &pool,
        &h,
        &s,
        &["CORNER CAFE", "BOOKSHOP NORTH", "BOOKSHOP SOUTH"],
    )
    .await;
    let other = file(&pool, &h, &s, &["BOOKSHOP WEST"]).await;
    let same = file(&pool, &h, &s, &["BOOKSHOP WEST 22"]).await;
    // Each file about its own rows only.
    assert_eq!(fake.rows().len(), 5);
    // Remote AI couldn't tell the counterparty.
    let tick = json!({ "counterparty_id": h.store, "confirmed": true });
    let r = set.send("PATCH", "/rows/0/2", tick).await;
    assert_eq!(r.body["confirmed"], json!(true), "{}", r.body);

    // The last isn't asked about: you confirmed it.
    let r = commit_as(&other, &s, &h.shopping).await.send().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(fake.rows(), ["BOOKSHOP NORTH", "BOOKSHOP WEST 22"]);
    assert_eq!(row(&set, 2).await["confirmed"], json!(true));
    // One more like it says nothing new.
    let r = commit_as(&same, &s, &h.shopping).await.send().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(fake.rows(), Vec::<String>::new());

    // Asked for, it's about every row still unsure, except yours.
    let r = call(&pool, "POST", format!("{}/refresh", set.path))
        .token(&h.t)
        .if_match(&set.get().await.etag())
        .suggestions(s.clone())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(fake.rows(), ["BOOKSHOP NORTH", "CORNER CAFE"]);
    assert_eq!(row(&set, 2).await["confirmed"], json!(true));
}

/// Until it's been asked about something.
async fn until_asked(fake: &Fake) {
    for _ in 0..400 {
        if !fake.asked.lock().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("it's never asked");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_answer_never_replaces_what_you_did_meanwhile(pool: PgPool) {
    let h = H::new(&pool).await;
    spend(&pool, &h, "2026-02-01", "CORNER CAFE").await;
    let fake = Arc::new(Fake {
        unsure: true,
        ..Fake::default()
    });
    let s = with_remote(&fake);
    let set = file(&pool, &h, &s, &["BOOKSHOP NORTH", "BOOKSHOP SOUTH"]).await;
    let other = file(&pool, &h, &s, &["BOOKSHOP WEST"]).await;
    fake.rows();
    let before = row(&set, 0).await;
    assert_eq!(before["category_id"], json!(h.shopping), "{before}");

    let commit = commit_as(&other, &s, &h.shopping).await;
    let asking = fake.gate.lock().await;
    // It doesn't wait for remote AI.
    let r = commit.send_only().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    until_asked(&fake).await;
    // What was suggested can be used meanwhile.
    let meanwhile = row(&set, 0).await;
    assert_eq!(meanwhile["category_id"], json!(h.shopping), "{meanwhile}");
    // Remote AI couldn't tell the counterparty.
    let tick = json!({ "counterparty_id": h.store, "confirmed": true });
    let r = set.send("PATCH", "/rows/0/0", tick).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let etag = set.get().await.etag();
    drop(asking);
    s.settled().await;

    assert_eq!(row(&set, 0).await, r.body);
    // The other row took its answer.
    assert_ne!(set.get().await.etag(), etag);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_commit_drops_the_questions_left_and_starts_over(pool: PgPool) {
    let h = H::new(&pool).await;
    spend(&pool, &h, "2026-02-01", "CORNER CAFE").await;
    let fake = Arc::new(Fake {
        unsure: true,
        ..Fake::default()
    });
    let s = with_remote(&fake);
    let names = [
        "BOOKSHOP EAST",
        "BOOKSHOP NORTH",
        "BOOKSHOP SOUTH",
        "BOOKSHOP UPTOWN",
    ];
    let _set = file(&pool, &h, &s, &names).await;
    let first = file(&pool, &h, &s, &["BOOKSHOP WEST"]).await;
    let second = file(&pool, &h, &s, &["BOOKSHOP WEST 22"]).await;
    let first = commit_as(&first, &s, &h.shopping).await;
    let r = {
        fake.rows();
        let _asking = fake.gate.lock().await;
        let r = first.send_only().await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        until_asked(&fake).await;
        commit_as(&second, &s, &h.shopping).await.send_only().await
    };
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    s.settled().await;
    // The first two, whose answers came too late, twice; the others once.
    assert_eq!(
        fake.rows(),
        [names[0], names[0], names[1], names[1], names[2], names[3]]
    );
}
