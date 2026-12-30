//! Suggestions in staging: a statement's suggested account and
//! rows' suggested labels, how review shows them, what commit takes and what
//! it records. The suggesters themselves come later; these tests store
//! suggestions directly. Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::household::{H, create};
use common::{Response, call};
use serde_json::{Value, json};
use sqlx::PgPool;
use store::imports::{AccountSuggestion, SuggestionRow};
use suggest_local_ai::{METHODS, in_use, params::IN_USE};
use uuid::Uuid;

const CSV: &str = "Date,Description,Amount\n\
03/01/2026,COFFEE,-4.50\n\
03/02/2026,GROCER,-80.00\n";

async fn read(pool: &PgPool, h: &H, id: &str) -> Response {
    h.send(pool, "GET", &format!("/api/v1/staging/{id}"), None)
        .await
}

async fn rows(pool: &PgPool, h: &H, id: &str) -> Vec<Value> {
    let r = h
        .send(pool, "GET", &format!("/api/v1/staging/{id}/rows"), None)
        .await;
    r.body["items"].as_array().unwrap().clone()
}

async fn patch(pool: &PgPool, h: &H, path: String, body: Value) -> Response {
    let id = path.split('/').nth(4).unwrap().to_owned();
    let etag = read(pool, h, &id).await.etag();
    let r = call(pool, "PATCH", path)
        .token(&h.t)
        .if_match(&etag)
        .json(body)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r
}

async fn commit(pool: &PgPool, h: &H, id: &str) -> Response {
    let etag = read(pool, h, id).await.etag();
    call(pool, "POST", format!("/api/v1/staging/{id}/commit"))
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await
}

async fn suggester(pool: &PgPool, kind: &str, name: &str) -> Uuid {
    let mut db = pool.acquire().await.unwrap();
    store::imports::suggester(&mut db, kind, name, "1", &json!({ "snapshot": "test" }))
        .await
        .unwrap()
}

fn uuid(s: &str) -> Uuid {
    s.parse().unwrap()
}

fn label(
    position: i32,
    label: &str,
    value: Option<&str>,
    by: Uuid,
    confidence: i16,
) -> SuggestionRow {
    SuggestionRow {
        statement: 0,
        position,
        label: label.to_owned(),
        value: value.map(uuid),
        account_id: None,
        suggester_id: by,
        confidence,
        reason: format!("like a past {label}"),
    }
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_suggested_account_counts_only_when_confident(pool: PgPool) {
    let h = H::new(&pool).await;
    let r = call(&pool, "POST", "/api/v1/staging/files?file_name=march.csv")
        .token(&h.t)
        .bytes(CSV.as_bytes().to_vec())
        .send()
        .await;
    let id = r.id();
    let local = suggester(&pool, "local", in_use().name()).await;
    // The same identity is the same suggester.
    assert_eq!(suggester(&pool, "local", in_use().name()).await, local);

    let suggest = |confidence: i16| {
        let pool = pool.clone();
        let (id, account) = (uuid(&id), uuid(&h.alex_checking));
        async move {
            store::imports::set_account_suggestion(
                &pool,
                id,
                0,
                Some(&AccountSuggestion {
                    account_id: account,
                    suggester_id: local,
                    confidence,
                    reason: "its rows look like this account's".to_owned(),
                }),
            )
            .await
            .unwrap();
        }
    };
    // Not confident: shown, but the rows still wait for an account.
    suggest(600).await;
    let r = patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/statements/0"),
        json!({ "account_id": null }),
    )
    .await;
    let s = &r.body["statements"][0];
    assert_eq!(s.get("account_id"), Some(&Value::Null));
    assert_eq!(
        (
            &s["suggested_account"]["account_id"],
            &s["suggested_account"]["confident"],
            &s["suggested_account"]["suggester"]["kind"],
            &s["rows"]["incomplete"]
        ),
        (
            &json!(h.alex_checking),
            &json!(false),
            &json!("local"),
            &json!(2)
        )
    );
    let r = commit(&pool, &h, &id).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    // Confident: the rows are worked out against it.
    suggest(950).await;
    let r = patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/statements/0"),
        json!({ "account_id": null }),
    )
    .await;
    let s = &r.body["statements"][0];
    assert_eq!(
        (&s["account_id"], &s["account_suggested"], &s["state"]),
        (&json!(h.alex_checking), &json!(true), &json!("unconfirmed"))
    );
    assert_eq!(r.body["readiness"]["accounts_unconfirmed"], json!(1));
    // At 100% it's as sure as your own choice.
    suggest(1000).await;
    let r = read(&pool, &h, &id).await;
    assert_eq!(r.body["readiness"]["accounts_unconfirmed"], json!(0));
    suggest(950).await;
    // Confirming it makes it the statement's own; unticking, a
    // suggestion again.
    let statement = |r: &Response| {
        let s = &r.body["statements"][0];
        (
            s["account_suggested"].clone(),
            s["confirmed"].clone(),
            s["state"].clone(),
        )
    };
    let path = format!("/api/v1/staging/{id}/statements/0");
    let r = patch(&pool, &h, path.clone(), json!({ "confirmed": true })).await;
    assert_eq!(statement(&r), (json!(false), json!(true), json!("ready")));
    let r = patch(&pool, &h, path.clone(), json!({ "confirmed": false })).await;
    assert_eq!(
        statement(&r),
        (json!(true), json!(false), json!("unconfirmed"))
    );
    let r = call(&pool, "PATCH", &path)
        .token(&h.t)
        .if_match(&read(&pool, &h, &id).await.etag())
        .json(json!({ "account_id": h.alex_checking, "confirmed": true }))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    // Picking it makes it the statement's own too.
    let r = patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/statements/0"),
        json!({ "account_id": h.alex_checking }),
    )
    .await;
    assert_eq!(statement(&r), (json!(false), json!(false), json!("ready")));
    // Taken as shown on commit, and recorded.
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/statements/0"),
        json!({ "account_id": null }),
    )
    .await;
    for position in [0, 1] {
        patch(
            &pool,
            &h,
            format!("/api/v1/staging/{id}/rows/0/{position}"),
            json!({ "counterparty_id": null, "category_id": h.shopping, "purpose_id": h.alex }),
        )
        .await;
    }
    let r = commit(&pool, &h, &id).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let (label, suggested, committed, confidence): (String, Uuid, Uuid, i16) = sqlx::query_as(
        "SELECT label, suggested, committed, confidence FROM suggestion_outcome
             WHERE label = 'account'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (label.as_str(), suggested, committed, confidence),
        (
            "account",
            uuid(&h.alex_checking),
            uuid(&h.alex_checking),
            950
        )
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn suggested_labels_are_committed_unless_you_choose(pool: PgPool) {
    let h = H::new(&pool).await;
    let groceries = create(
        &pool,
        &h.t,
        "/api/v1/categories",
        json!({ "name": "Groceries" }),
    )
    .await;
    let dining = create(
        &pool,
        &h.t,
        "/api/v1/categories",
        json!({ "name": "Dining" }),
    )
    .await;
    let r = call(
        &pool,
        "POST",
        format!("/api/v1/staging/files?account_id={}", h.alex_checking),
    )
    .token(&h.t)
    .bytes(CSV.as_bytes().to_vec())
    .send()
    .await;
    let id = r.id();
    let rule = suggester(&pool, "rule", "rules").await;
    let remote = suggester(&pool, "remote", "a-deployment/a-model").await;
    let mut db = pool.acquire().await.unwrap();
    store::imports::set_suggestions(
        &mut db,
        uuid(&id),
        0,
        &[0, 1, 2, 3, 4],
        &[
            // The coffee: all three confident.
            label(0, "counterparty", Some(&h.store), rule, 1000),
            label(0, "category", Some(&dining), rule, 1000),
            label(0, "purpose", Some(&h.alex), rule, 1000),
            // The grocer: a confident counterparty, an unsure category
            // (taken, unconfirmed), and a purpose of "none", which names no
            // one: missing.
            label(1, "counterparty", Some(&h.store), remote, 930),
            label(1, "category", Some(&groceries), remote, 610),
            label(1, "purpose", None, rule, 1000),
        ],
    )
    .await
    .unwrap();
    drop(db);

    let all = rows(&pool, &h, &id).await;
    assert_eq!(
        (
            &all[0]["counterparty_id"],
            &all[0]["category_id"],
            all[0].get("purpose_id"),
            &all[0]["missing"],
            &all[0]["chosen"]
        ),
        (
            &json!(h.store),
            &json!(dining),
            Some(&json!(h.alex)),
            &json!([]),
            &json!([])
        )
    );
    let s = &all[1]["suggestions"];
    assert_eq!(
        (
            &s[0]["label"],
            &s[0]["confidence"],
            &s[0]["confident"],
            &s[0]["suggester"]["name"]
        ),
        (
            &json!("category"),
            &json!(610),
            &json!(false),
            &json!("a-deployment/a-model")
        )
    );
    assert_eq!(
        (
            &all[1]["counterparty_id"],
            &all[1]["category_id"],
            &all[1]["missing"],
            &all[1]["state"]
        ),
        (
            &json!(h.store),
            &json!(groceries),
            &json!(["purpose"]),
            &json!("incomplete")
        )
    );
    let r = commit(&pool, &h, &id).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(
        r.body["detail"]
            .as_str()
            .unwrap()
            .contains("statement 0 row 1 (purpose)"),
        "{}",
        r.body
    );
    // An omitted row needs nothing.
    let r = patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/1"),
        json!({ "decision": "omit" }),
    )
    .await;
    assert_eq!(
        (&r.body["missing"], &r.body["state"]),
        (&json!([]), &json!("omitted"))
    );
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/1"),
        json!({ "decision": null }),
    )
    .await;
    // Accept the unsure category, choose the purpose; override the coffee's
    // category.
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/1"),
        json!({ "category_id": groceries, "purpose_id": h.household }),
    )
    .await;
    let r = patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/0"),
        json!({ "category_id": groceries }),
    )
    .await;
    assert_eq!(
        (&r.body["category_id"], &r.body["chosen"]),
        (&json!(groceries), &json!(["category"]))
    );
    let r = commit(&pool, &h, &id).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    let batch = r.body["import_batch_id"].as_str().unwrap();
    let list = h
        .send(
            &pool,
            "GET",
            &format!("/api/v1/transactions?import_batch_id={batch}"),
            None,
        )
        .await;
    let got: Vec<(Value, Value, Value)> = list.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let s = &t["splits"][0];
            (
                s["to"]["counterparty_id"].clone(),
                s["category_id"].clone(),
                s.get("purpose_id").cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    assert!(
        got.contains(&(json!(h.store), json!(groceries), json!(h.household))),
        "{got:?}"
    );
    // Each suggestion is recorded with what was committed.
    let mut outcomes: Vec<(String, i16, bool)> = sqlx::query_as(
        "SELECT label, confidence,
                (suggested IS NOT DISTINCT FROM committed
                 AND suggested_decision IS NOT DISTINCT FROM committed_decision)
         FROM suggestion_outcome ORDER BY label, confidence",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    outcomes.sort();
    assert_eq!(
        outcomes,
        [
            ("category".into(), 610, true),
            ("category".into(), 1000, false),
            ("counterparty".into(), 930, true),
            ("counterparty".into(), 1000, true),
            // Matching's: both rows added, as suggested.
            ("decision".into(), 1000, true),
            ("decision".into(), 1000, true),
            ("purpose".into(), 1000, false),
            ("purpose".into(), 1000, true),
        ]
    );
}

/// Ten months of history: coffee on Alex's card for the household, pay into
/// Alex's checking.
async fn history(pool: &PgPool, h: &H) -> (String, String, String) {
    let dining = create(
        pool,
        &h.t,
        "/api/v1/categories",
        json!({ "name": "Dining" }),
    )
    .await;
    let salary = create(
        pool,
        &h.t,
        "/api/v1/categories",
        json!({ "name": "Salary" }),
    )
    .await;
    let employer = create(
        pool,
        &h.t,
        "/api/v1/counterparties",
        json!({ "name": "Acme" }),
    )
    .await;
    for month in 1..=10 {
        for day in [3, 12, 21] {
            let date = format!("2025-{month:02}-{day:02}");
            let split = |from: Value, to: Value, category: &str, purpose: Option<&str>| {
                let mut s = json!({ "from": from, "to": to, "category_id": category });
                if let Some(p) = purpose {
                    s["purpose_id"] = json!(p);
                }
                s
            };
            for (description, s) in [
                (
                    format!("SQ *CORNER CAFE #04{day} {month:02}/{day:02}"),
                    split(
                        h.leg(h.acct(&h.alex_credit), "4.75"),
                        h.leg(("counterparty_id", &h.store), "4.75"),
                        &dining,
                        Some(&h.household),
                    ),
                ),
                (
                    format!("ACME PAYROLL DEP {month}{day}0001"),
                    split(
                        h.leg(("counterparty_id", &employer), "1000.00"),
                        h.leg(h.acct(&h.alex_checking), "1000.00"),
                        &salary,
                        Some(&h.alex),
                    ),
                ),
            ] {
                let r = h
                    .send(
                        pool,
                        "POST",
                        "/api/v1/transactions",
                        Some(json!({ "date": date, "description": description, "splits": [s] })),
                    )
                    .await;
                assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
            }
        }
    }
    (dining, salary, employer)
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn local_ai_suggests_the_account_and_the_labels(pool: PgPool) {
    let h = H::new(&pool).await;
    let (dining, _, _) = history(&pool, &h).await;
    let csv = "Date,Description,Amount\n\
               11/03/2025,SQ *CORNER CAFE #0403 11/03,-4.75\n\
               11/12/2025,SQ *CORNER CAFE #0412 11/12,-5.25\n\
               11/14/2025,UNHEARD OF HARDWARE,-19.99\n";
    let r = call(&pool, "POST", "/api/v1/staging/files?file_name=card.csv")
        .token(&h.t)
        .bytes(csv.as_bytes().to_vec())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let id = r.id();
    // The rows look like the card's: its account, confidently, by local AI.
    let s = &r.body["statements"][0];
    assert_eq!(
        (
            &s["account_id"],
            &s["account_suggested"],
            &s["suggested_account"]["confident"],
            &s["suggested_account"]["suggester"]["name"],
            &s["state"],
        ),
        (
            &json!(h.alex_credit),
            &json!(true),
            &json!(true),
            &json!(in_use().name()),
            &json!("unconfirmed")
        ),
        "{s}"
    );
    let all = rows(&pool, &h, &id).await;
    // The coffee: all three labels, confidently; the household as purpose.
    assert_eq!(
        (
            &all[0]["counterparty_id"],
            &all[0]["category_id"],
            &all[0]["purpose_id"],
            &all[0]["missing"],
        ),
        (
            &json!(h.store),
            &json!(dining),
            &json!(h.household),
            &json!([])
        ),
        "{}",
        all[0]
    );
    let local = &all[0]["suggestions"][0]["suggester"];
    assert_eq!(
        (&local["kind"], &local["version"]),
        (&json!("local"), &json!(in_use().version()))
    );
    assert!(local["details"]["snapshot"].is_string(), "{local}");
    // A stranger: nothing confident, so it isn't ready.
    assert!(
        all[2]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["confident"] == json!(false)),
        "{}",
        all[2]
    );
    assert_ne!(all[2]["state"], json!("ready"), "{}", all[2]);

    // A label you choose stays yours when the account changes and the rows
    // are suggested again.
    let mine = create(
        &pool,
        &h.t,
        "/api/v1/categories",
        json!({ "name": "Treats" }),
    )
    .await;
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/1"),
        json!({ "category_id": mine }),
    )
    .await;
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/statements/0"),
        json!({ "account_id": h.alex_checking }),
    )
    .await;
    let all = rows(&pool, &h, &id).await;
    let row = &all[1];
    assert_eq!(
        (&row["category_id"], &row["chosen"], &row["counterparty_id"]),
        (&json!(mine), &json!(["category"]), &json!(h.store)),
        "{row}"
    );
    assert!(
        row["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["label"] == "category" && s["value"] == json!(dining)),
        "what it was suggested is kept, to record: {row}"
    );
}

/// A file is suggested for once: suggesting again in the background is for the
/// others, and would change the set while you review it.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_file_is_not_suggested_for_again_after_itself(pool: PgPool) {
    let h = H::new(&pool).await;
    history(&pool, &h).await;
    // What's saved is never what was suggested, so suggesting again always
    // changes the set.
    for q in [
        "create function lower_it() returns trigger language plpgsql as
         $$ begin new.confidence := new.confidence / 2; return new; end $$",
        "create trigger lower_it before insert on staged_suggestion
         for each row execute function lower_it()",
    ] {
        sqlx::query(q).execute(&pool).await.unwrap();
    }
    let upload = async |name: &str, amount: &str| {
        let csv = format!("Date,Description,Amount\n11/03/2025,SQ *CORNER CAFE,-{amount}\n");
        call(
            &pool,
            "POST",
            format!("/api/v1/staging/files?file_name={name}"),
        )
        .token(&h.t)
        .bytes(csv.into_bytes())
        .send()
        .await
    };
    let first = upload("first.csv", "4.75").await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    assert_eq!(read(&pool, &h, &first.id()).await.etag(), first.etag());
    let second = upload("second.csv", "5.25").await;
    assert_eq!(read(&pool, &h, &second.id()).await.etag(), second.etag());
    assert_ne!(read(&pool, &h, &first.id()).await.etag(), first.etag());
}

/// The newest evaluation, once it isn't running.
async fn evaluated(pool: &PgPool, h: &H) -> Value {
    for _ in 0..200 {
        let r = h
            .send(pool, "GET", "/api/v1/suggesters/evaluations", None)
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        if r.body["items"][0]["state"] != "running" {
            return r.body["items"][0].clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("it's still running");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_evaluation_compares_versions_on_past_months(pool: PgPool) {
    let h = H::new(&pool).await;
    let path = "/api/v1/suggesters/evaluations";
    let empty = h.send(&pool, "POST", path, Some(json!({}))).await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    history(&pool, &h).await;

    let r = h.send(&pool, "GET", "/api/v1/suggesters", None).await;
    assert_eq!(
        r.body["local"],
        json!(
            METHODS
                .iter()
                .map(|m| json!({ "id": m.id(), "in_use": m.id() == IN_USE }))
                .collect::<Vec<_>>()
        )
    );

    let r = h
        .send(&pool, "POST", path, Some(json!({ "months": 2 })))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    // October isn't over: the two before it.
    assert_eq!(
        (&r.body["from"], &r.body["to"], &r.body["state"]),
        (&json!("2025-08"), &json!("2025-09"), &json!("running"))
    );
    let e = evaluated(&pool, &h).await;
    assert_eq!(
        (&e["state"], &e["months_done"]),
        (&json!("done"), &json!(2)),
        "{e}"
    );
    let result = &e["result"];
    assert_eq!(result["transactions"], json!(12));
    // Remote AI isn't configured.
    assert_eq!(result.get("requests"), Some(&Value::Null));
    let versions = result["versions"].as_array().unwrap();
    assert_eq!(versions.len(), METHODS.len());
    // What's in use comes first.
    for (i, v) in versions.iter().enumerate() {
        assert_eq!(v["in_use"], json!(i == 0));
        assert_eq!(v["local"] == json!(IN_USE), i == 0, "{v}");
    }
    let counterparty = &versions[0]["labels"][0];
    assert_eq!(
        (
            &counterparty["label"],
            &counterparty["asked"],
            &counterparty["right"],
            &counterparty["gained"]
        ),
        (&json!("counterparty"), &json!(12), &json!(12), &json!(0)),
        "{counterparty}"
    );

    for bad in [
        json!({ "months": 0 }),
        json!({ "months": 25 }),
        json!({ "local": ["magic-v9"] }),
        json!({ "questions": [999] }),
        json!({ "remote": true }),
    ] {
        let r = h.send(&pool, "POST", path, Some(bad.clone())).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }

    let id = e["id"].as_str().unwrap();
    let r = h.send(&pool, "DELETE", &format!("{path}/{id}"), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = h.send(&pool, "GET", path, None).await;
    assert_eq!(r.body["items"], json!([]));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn one_evaluation_runs_at_a_time(pool: PgPool) {
    let h = H::new(&pool).await;
    history(&pool, &h).await;
    sqlx::query(
        "INSERT INTO ai_evaluation (id, first_month, months, remote)
         VALUES (gen_random_uuid(), '2025-01-01', 1, false)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let path = "/api/v1/suggesters/evaluations";
    let r = h.send(&pool, "POST", path, Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    // It isn't, after a restart.
    api::Suggestions::default().start(pool.clone()).await;
    let e = evaluated(&pool, &h).await;
    assert_eq!(
        (&e["state"], &e["failure"]),
        (&json!("failed"), &json!("the server restarted"))
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn ai_suggestions_short_of_certain_are_unconfirmed(pool: PgPool) {
    let h = H::new(&pool).await;
    let r = call(
        &pool,
        "POST",
        format!("/api/v1/staging/files?account_id={}", h.alex_checking),
    )
    .token(&h.t)
    .bytes(CSV.as_bytes().to_vec())
    .send()
    .await;
    let id = r.id();
    let rule = suggester(&pool, "rule", "rules").await;
    let remote = suggester(&pool, "remote", "a-deployment/a-model").await;
    let set = |by: [Uuid; 2], confidence: i16| {
        let (pool, id, store, alex, shopping) = (
            pool.clone(),
            uuid(&id),
            h.store.clone(),
            h.alex.clone(),
            h.shopping.clone(),
        );
        async move {
            let mut db = pool.acquire().await.unwrap();
            let mut all = Vec::new();
            for (position, by) in [0, 1].into_iter().zip(by) {
                for l in ["counterparty", "category", "purpose"] {
                    let value = match l {
                        "counterparty" => Some(store.as_str()),
                        "purpose" => Some(alex.as_str()),
                        _ => Some(shopping.as_str()),
                    };
                    all.push(label(position, l, value, by, confidence));
                }
            }
            store::imports::set_suggestions(&mut db, id, 0, &[0, 1, 2, 3, 4], &all)
                .await
                .unwrap();
        }
    };
    // A rule's, from when there were rules, counts as yours: ready.
    set([rule, rule], 950).await;
    assert_eq!(
        read(&pool, &h, &id).await.body["readiness"]["state"],
        json!("ready")
    );
    // An AI suggestion would commit too, but you haven't seen it.
    set([rule, remote], 950).await;
    let ready = read(&pool, &h, &id).await.body["readiness"].clone();
    assert_eq!(
        (&ready["state"], &ready["rows"]["unconfirmed"]),
        (&json!("unconfirmed"), &json!(1))
    );
    assert_eq!(rows(&pool, &h, &id).await[1]["state"], json!("unconfirmed"));
    // One at 100% is as sure as your own choice: ready.
    set([rule, remote], 1000).await;
    let ready = read(&pool, &h, &id).await.body["readiness"].clone();
    assert_eq!(
        (&ready["state"], &ready["rows"]["unconfirmed"]),
        (&json!("ready"), &json!(0))
    );
    set([rule, remote], 950).await;
    // So committing every ready import leaves it.
    let r = h
        .send(
            &pool,
            "POST",
            "/api/v1/staging/commit-ready",
            Some(json!({ "ids": [id] })),
        )
        .await;
    assert_eq!(r.body["results"][0]["skipped"], json!("it isn't ready"));
    // Choosing it yourself makes it ready.
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/1"),
        json!({ "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.alex }),
    )
    .await;
    assert_eq!(
        read(&pool, &h, &id).await.body["readiness"]["state"],
        json!("ready")
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn confirmed_rows_make_an_import_ready_until_they_change(pool: PgPool) {
    let h = H::new(&pool).await;
    let r = call(
        &pool,
        "POST",
        format!("/api/v1/staging/files?account_id={}", h.alex_checking),
    )
    .token(&h.t)
    .bytes(CSV.as_bytes().to_vec())
    .send()
    .await;
    let id = r.id();
    let remote = suggester(&pool, "remote", "a-deployment/a-model").await;
    // Both rows labeled by remote AI, sure but not certain; `purposes` are
    // each row's purpose.
    let set = |purposes: [&str; 2]| {
        let (pool, id, store, shopping) =
            (pool.clone(), uuid(&id), h.store.clone(), h.shopping.clone());
        let purposes = purposes.map(str::to_owned);
        async move {
            let mut db = pool.acquire().await.unwrap();
            let mut all = Vec::new();
            for (position, purpose) in [0, 1].into_iter().zip(&purposes) {
                all.push(label(position, "counterparty", Some(&store), remote, 950));
                all.push(label(position, "category", Some(&shopping), remote, 950));
                all.push(label(position, "purpose", Some(purpose), remote, 950));
            }
            store::imports::set_suggestions(&mut db, id, 0, &[0, 1, 2, 3, 4], &all)
                .await
                .unwrap();
        }
    };
    let readiness = |pool: PgPool, id: String, t: String| async move {
        let r = call(&pool, "GET", format!("/api/v1/staging/{id}"))
            .token(&t)
            .send()
            .await;
        let ready = &r.body["readiness"];
        (ready["state"].clone(), ready["rows"]["unconfirmed"].clone())
    };
    let review = |rows: Value, confirmed: bool| {
        let (pool, id, t) = (pool.clone(), id.clone(), h.t.clone());
        async move {
            let etag = call(&pool, "GET", format!("/api/v1/staging/{id}"))
                .token(&t)
                .send()
                .await
                .etag();
            call(&pool, "POST", format!("/api/v1/staging/{id}/confirm"))
                .token(&t)
                .if_match(&etag)
                .json(json!({ "rows": rows, "confirmed": confirmed }))
                .send()
                .await
        }
    };
    let state = || readiness(pool.clone(), id.clone(), h.t.clone());
    set([&h.alex, &h.alex]).await;
    assert_eq!(state().await, (json!("unconfirmed"), json!(2)));

    // You read one row's suggestions and agree: it counts as yours.
    let r = patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/0"),
        json!({ "confirmed": true }),
    )
    .await;
    assert_eq!(r.body["confirmed"], json!(true));
    assert_eq!(state().await, (json!("unconfirmed"), json!(1)));
    // Both, at once: ready.
    let both = json!([{ "statement": 0, "position": 0 }, { "statement": 0, "position": 1 }]);
    let r = review(both.clone(), true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["readiness"]["state"], json!("ready"));

    // A suggestion that changes under a tick undoes it.
    set([&h.alex, &h.household]).await;
    assert_eq!(state().await, (json!("unconfirmed"), json!(1)));
    let all = rows(&pool, &h, &id).await;
    assert_eq!(
        (&all[0]["confirmed"], &all[1]["confirmed"]),
        (&json!(true), &json!(false))
    );
    // A tick can be taken back.
    let r = review(both.clone(), false).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(state().await, (json!("unconfirmed"), json!(2)));

    // A row that needs a label can't be ticked: nothing to agree with.
    {
        let mut db = pool.acquire().await.unwrap();
        store::imports::set_suggestions(&mut db, uuid(&id), 0, &[0, 1, 2, 3, 4], &[])
            .await
            .unwrap();
    }
    let etag = read(&pool, &h, &id).await.etag();
    let r = call(&pool, "PATCH", format!("/api/v1/staging/{id}/rows/0/0"))
        .token(&h.t)
        .if_match(&etag)
        .json(json!({ "confirmed": true }))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    // Ticking many leaves such rows as they are.
    let r = review(both, true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["readiness"]["state"], json!("incomplete"));
    assert_eq!(rows(&pool, &h, &id).await[0]["confirmed"], json!(false));
    // Rows not in the import are refused.
    let r = review(json!([{ "statement": 0, "position": 9 }]), true).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
}

/// Two levels' answers, stored as if they had been given: remote AI's shown,
/// local AI's not.
async fn answers(pool: &PgPool, id: &str, position: i32, shown: &str, unshown: &str) {
    let local = suggester(pool, "local", in_use().name()).await;
    let remote = suggester(pool, "remote", "decision-model").await;
    let mut db = pool.acquire().await.unwrap();
    let id = uuid(id);
    let keys = [(0, 0), (0, 1)];
    let mut s = store::imports::suggestions(&mut *db, id, &keys)
        .await
        .unwrap();
    s.retain(|s| s.position != position || s.label != "category");
    s.push(label(position, "category", Some(shown), remote, 700));
    store::imports::set_suggestions(&mut db, id, 0, &[0, 1, 2, 3, 4], &s)
        .await
        .unwrap();
    let mut u = store::imports::unshown(&mut *db, id).await.unwrap();
    u.push(store::imports::UnshownRow {
        statement: 0,
        position,
        label: "category".into(),
        suggester_id: local,
        value: Some(uuid(unshown)),
        confidence: 500,
    });
    store::imports::set_unshown(&mut db, id, 0, &[0, 1, 2, 3, 4], &u)
        .await
        .unwrap();
}

async fn refresh(pool: &PgPool, h: &H, id: &str) {
    let etag = read(pool, h, id).await.etag();
    let r = call(pool, "POST", format!("/api/v1/staging/{id}/refresh"))
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn every_answer_is_recorded_with_your_correction(pool: PgPool) {
    let h = H::new(&pool).await;
    let (dining, salary, _) = history(&pool, &h).await;
    let r = call(
        &pool,
        "POST",
        format!("/api/v1/staging/files?account_id={}", h.alex_checking),
    )
    .token(&h.t)
    .bytes(CSV.as_bytes().to_vec())
    .send()
    .await;
    let id = r.id();
    answers(&pool, &id, 0, &h.shopping, &dining).await;
    answers(&pool, &id, 1, &h.shopping, &salary).await;
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/0"),
        json!({ "counterparty_id": h.store, "category_id": dining, "purpose_id": h.alex }),
    )
    .await;
    // The second goes to two categories.
    let part = |amount: &str, category: &str| {
        json!({ "amount": amount, "counterparty_id": h.store, "category_id": category,
                "purpose_id": h.alex })
    };
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/1"),
        json!({ "splits": [part("30.00", &dining), part("50.00", &h.shopping)] }),
    )
    .await;
    // Suggesting again asks nothing about what you chose, and forgets nothing.
    refresh(&pool, &h, &id).await;
    let r = commit(&pool, &h, &id).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    let r = h
        .send(&pool, "GET", "/api/v1/suggesters/labeled", None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let mine: Vec<Value> = r.body["answers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["label"] == "category" && a["committed"] != Value::Null)
        .map(|a| {
            json!([
                a["level"],
                a["shown"],
                a["suggested"],
                a["committed"],
                a["chosen_by"]
            ])
        })
        .collect();
    assert_eq!(
        mine,
        [
            json!(["remote", true, h.shopping, dining, "person"]),
            json!(["local", false, dining, dining, "person"]),
        ],
        "{}",
        r.body["answers"]
    );
    let coffee = r.body["examples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["bank_description"] == "COFFEE")
        .unwrap();
    assert_eq!(
        (&coffee["date"], &coffee["amount"], &coffee["category"]),
        (&json!("2026-03-01"), &json!("-4.50"), &json!(dining))
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_correction_beats_a_confident_suggestion_for_the_rest(pool: PgPool) {
    let h = H::new(&pool).await;
    history(&pool, &h).await;
    let csv = "Date,Description,Amount\n03/01/2026,CORNER CAFE 77,-4.50\n";
    let r = call(
        &pool,
        "POST",
        format!("/api/v1/staging/files?account_id={}", h.alex_credit),
    )
    .token(&h.t)
    .bytes(csv.as_bytes().to_vec())
    .send()
    .await;
    let id = r.id();
    let remote = suggester(&pool, "remote", "decision-model").await;
    let mut db = pool.acquire().await.unwrap();
    // Sure it's a transfer, which has no category or purpose: wrong.
    let mut wrong = label(0, "counterparty", None, remote, 950);
    wrong.account_id = Some(uuid(&h.alex_checking));
    store::imports::set_suggestions(&mut db, uuid(&id), 0, &[0, 1, 2, 3, 4], &[wrong])
        .await
        .unwrap();
    drop(db);
    patch(
        &pool,
        &h,
        format!("/api/v1/staging/{id}/rows/0/0"),
        json!({ "counterparty_id": h.store }),
    )
    .await;
    refresh(&pool, &h, &id).await;
    let row = rows(&pool, &h, &id).await.remove(0);
    assert_eq!(row["counterparty_id"], json!(h.store));
    let labels: Vec<&Value> = row["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["label"])
        .collect();
    assert_eq!(labels, ["category", "counterparty", "purpose"], "{row}");
}

/// Learns how many examples there are, and suggests nothing.
struct Counts;

struct Silent(suggest::Identity);

impl suggest::Method for Counts {
    fn name(&self) -> &'static str {
        "counts"
    }

    fn version(&self) -> &'static str {
        "1"
    }

    fn learn(&self, history: &suggest::History) -> Option<Value> {
        Some(json!(history.examples.len()))
    }

    fn train(&self, _: &suggest::History, learned: Option<&Value>) -> Box<dyn suggest::Suggester> {
        Box::new(Silent(suggest::Identity {
            kind: suggest::Kind::Local,
            name: "counts".to_owned(),
            version: "1".to_owned(),
            details: json!({ "learned": learned }),
        }))
    }
}

impl suggest::Suggester for Silent {
    fn identity(&self) -> &suggest::Identity {
        &self.0
    }

    /// Unsure of everything, so that it's recorded.
    fn labels(&self, rows: &[suggest::Row]) -> Vec<suggest::Proposal> {
        rows.iter()
            .map(|_| suggest::Proposal {
                counterparty: Some(suggest::Guess {
                    value: suggest::Value::None,
                    confidence: 1,
                    reason: "a test".to_owned(),
                }),
                ..suggest::Proposal::default()
            })
            .collect()
    }

    fn account(&self, _: &suggest::Statement) -> Option<suggest::Guess<Uuid>> {
        None
    }
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn local_ai_learns_after_a_commit(pool: PgPool) {
    let h = H::new(&pool).await;
    let ai = api::Suggestions::new(Some(&Counts));
    let upload = async |csv: &'static str| {
        let r = call(
            &pool,
            "POST",
            format!("/api/v1/staging/files?account_id={}", h.alex_checking),
        )
        .token(&h.t)
        .suggestions(ai.clone())
        .bytes(csv.as_bytes().to_vec())
        .send()
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        r.id()
    };
    let id = upload(CSV).await;
    for position in [0, 1] {
        patch(
            &pool,
            &h,
            format!("/api/v1/staging/{id}/rows/0/{position}"),
            json!({ "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.household }),
        )
        .await;
    }
    let etag = read(&pool, &h, &id).await.etag();
    let r = call(&pool, "POST", format!("/api/v1/staging/{id}/commit"))
        .token(&h.t)
        .if_match(&etag)
        .suggestions(ai.clone())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // In the background: wait for it.
    let mut learned = None;
    for _ in 0..100 {
        learned =
            sqlx::query_scalar::<_, Value>("SELECT model FROM learned WHERE method = 'counts-v1'")
                .fetch_optional(&pool)
                .await
                .unwrap();
        if learned.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(learned, Some(json!(2)));

    // The next file's suggestions come from it.
    upload("Date,Description,Amount\n03/09/2026,COFFEE,-4.75\n").await;
    let from_it: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM suggester WHERE name = 'counts' AND details = '{\"learned\": 2}'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(from_it, 1);
}
