//! Recurring expenses and income: what's due, the splits that pay it, and
//! what staging suggests. Needs `just db-up`.

use crate::common;
use crate::staging::{Set, create, delete, id, update};

use axum::http::StatusCode;
use common::household::{H, create as add};
use common::{Response, call};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::{Date, Duration, OffsetDateTime};

/// Days before today; the server may be a day behind.
fn ago(days: i64) -> Date {
    OffsetDateTime::now_utc().date() - Duration::days(days)
}

const PATH: &str = "/api/v1/recurring";

/// A new one: $15.49 to the store, every four weeks, first due `days` ago.
fn video(h: &H, days: i64) -> Value {
    json!({
        "name": "Video", "kind": "expense", "commodity_id": h.usd, "amount": "15.49",
        "rule": "FREQ=WEEKLY;INTERVAL=4", "first_due": ago(days),
        "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.household,
    })
}

/// Paid from Alex's card to the store, `days` ago, with a bank text.
async fn pay(pool: &PgPool, h: &H, days: i64, qty: &str, recurring: Option<&str>) -> String {
    let split = json!({
        "from": h.leg(h.acct(&h.alex_credit), qty),
        "to": h.leg(("counterparty_id", &h.store), qty),
        "purpose_id": h.household, "category_id": h.shopping, "recurring_id": recurring,
    });
    let body = json!({ "date": ago(days), "description": "VIDEO.COM", "splits": [split] });
    let r = h
        .send(pool, "POST", "/api/v1/transactions", Some(body))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.id()
}

async fn one(pool: &PgPool, h: &H, id: &str) -> Response {
    h.send(pool, "GET", &format!("{PATH}/{id}"), None).await
}

async fn change(pool: &PgPool, h: &H, method: &str, path: &str, body: Value) -> Response {
    let etag = h.send(pool, "GET", path, None).await.etag();
    call(pool, method, path)
        .token(&h.t)
        .if_match(&etag)
        .json(body)
        .send()
        .await
}

fn dues(r: &Response) -> Vec<(String, String, Option<String>)> {
    r.body["dues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let text = |v: &Value| v.as_str().map(str::to_owned);
            (
                text(&d["status"]).unwrap(),
                text(&d["expected"]).unwrap(),
                text(&d["payment"]["amount"]),
            )
        })
        .collect()
}

fn due(status: &str, expected: &str, paid: Option<&str>) -> (String, String, Option<String>) {
    (status.into(), expected.into(), paid.map(str::to_owned))
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_new_price_is_what_is_expected_next(pool: PgPool) {
    let h = H::new(&pool).await;
    let video = add(&pool, &h.t, PATH, video(&h, 60)).await;
    // Due 60, 32 and 4 days ago, and in 24 days.
    let paid = pay(&pool, &h, 59, "15.49", Some(&video)).await;
    pay(&pool, &h, 32, "17.99", Some(&video)).await;
    let r = one(&pool, &h, &video).await;
    assert_eq!(
        dues(&r),
        [
            due("paid", "15.49", Some("15.49")),
            due("paid", "15.49", Some("17.99")),
            // Nothing says yet it wasn't paid.
            due("unknown", "17.99", None),
            due("upcoming", "17.99", None),
        ]
    );
    assert_eq!(r.body["standing"], "current");

    // The new price is one of its amounts, from the due date it paid.
    let first = json!({ "from": ago(60), "amount": "15.49" });
    let new = json!({ "from": ago(32), "amount": "17.99", "paid": true });
    assert_eq!(r.body["amounts"], json!([first, new]));

    // Written down as they are, with one for later, nothing else changes.
    let path = format!("{PATH}/{video}");
    let later = json!({ "from": ago(0), "amount": "20.00" });
    let set = async |amounts: Value| {
        let r = change(&pool, &h, "PATCH", &path, json!({ "amounts": amounts })).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.body["amounts"], amounts);
        let r = one(&pool, &h, &video).await;
        dues(&r).into_iter().map(|d| d.1).collect::<Vec<_>>()
    };
    assert_eq!(
        set(json!([first, new, later])).await,
        ["15.49", "15.49", "17.99", "20.00"]
    );
    // A past one is corrected, whatever was paid then.
    let fixed = json!({ "from": ago(32), "amount": "16.99" });
    assert_eq!(
        set(json!([first, fixed, later])).await,
        ["15.49", "16.99", "16.99", "20.00"]
    );
    // Without it, the one before carries on.
    assert_eq!(
        set(json!([first, later])).await,
        ["15.49", "15.49", "15.49", "20.00"]
    );
    for bad in [
        json!([]),
        json!([{ "from": ago(1), "amount": "0" }]),
        json!([{ "from": ago(1), "amount": "1.234" }]),
        json!([first, first]),
    ] {
        let r = change(&pool, &h, "PATCH", &path, json!({ "amounts": bad })).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    }

    // The transactions it's paid by can be listed.
    let q = format!("recurring_id={video}&from={}&to={}", ago(59), ago(59));
    assert_eq!(h.totals(&pool, &q).await, h.usd_total(&json!("-15.49")));
    assert_eq!(h.totals(&pool, "recurring=false").await, json!([]));
    let r = h
        .send(&pool, "GET", &format!("/api/v1/transactions/{paid}"), None)
        .await;
    assert_eq!(r.body["splits"][0]["recurring_id"], json!(video));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn late_only_once_its_account_is_known_past_it(pool: PgPool) {
    let h = H::new(&pool).await;
    let video = add(&pool, &h.t, PATH, video(&h, 80)).await;
    // Due 80, 52 and 24 days ago, and in 4.
    pay(&pool, &h, 80, "15.49", Some(&video)).await;
    let status = async || {
        let r = one(&pool, &h, &video).await;
        let all: Vec<String> = dues(&r).into_iter().map(|d| d.0).collect();
        (all, r.body["standing"].as_str().unwrap().to_owned())
    };
    let (all, standing) = status().await;
    assert_eq!(all, ["paid", "unknown", "unknown", "upcoming"]);
    assert_eq!(standing, "current");
    pay(&pool, &h, 40, "3.00", None).await;
    let (all, standing) = status().await;
    assert_eq!(all, ["paid", "late", "unknown", "upcoming"]);
    assert_eq!(standing, "late");
    pay(&pool, &h, 10, "3.00", None).await;
    let (all, standing) = status().await;
    assert_eq!(all, ["paid", "late", "late", "upcoming"]);
    assert_eq!(standing, "looks_ended");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_split_pays_only_what_it_can(pool: PgPool) {
    let h = H::new(&pool).await;
    let video = add(&pool, &h.t, PATH, video(&h, 60)).await;
    let refused = async |from: (&str, &str), to: (&str, &str), extra: Value| {
        let mut extra = extra;
        extra["recurring_id"] = json!(video);
        let r = h.tx(&pool, "2026-03-01", from, to, "15.49", extra).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        r.body["detail"].as_str().unwrap().to_owned()
    };
    let checking = h.acct(&h.alex_checking);
    let labels = json!({ "category_id": h.shopping, "purpose_id": h.alex });
    let why = refused(("counterparty_id", &h.store), checking, labels).await;
    assert!(
        why.contains("is a recurring expense, and this is an income"),
        "{why}"
    );
    let why = refused(checking, h.acct(&h.joint_savings), json!({})).await;
    assert!(why.contains("only an expense or income"), "{why}");

    // One transaction's splits add up to one payment.
    let split = |qty: &str| {
        json!({ "from": h.leg(checking, qty), "to": h.leg(("counterparty_id", &h.store), qty),
                "purpose_id": h.alex, "category_id": h.shopping, "recurring_id": video })
    };
    let body =
        json!({ "date": ago(60), "description": "x", "splits": [split("10.00"), split("5.49")] });
    let r = h
        .send(&pool, "POST", "/api/v1/transactions", Some(body))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(
        dues(&one(&pool, &h, &video).await)[0],
        due("paid", "15.49", Some("15.49"))
    );

    // A second charge is one too many.
    pay(&pool, &h, 59, "15.49", Some(&video)).await;
    let r = one(&pool, &h, &video).await;
    assert_eq!(r.body["extra"].as_array().unwrap().len(), 1, "{}", r.body);

    for (field, bad) in [
        ("rule", "FREQ=MONTHLY;COUNT=3"),
        ("rule", "monthly"),
        ("ends", "1999-01-01"),
    ] {
        let path = format!("{PATH}/{video}");
        let r = change(&pool, &h, "PATCH", &path, json!({ field: bad })).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    }
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn from_a_transaction_with_its_past(pool: PgPool) {
    let h = H::new(&pool).await;
    for (days, qty) in [(120, "15.49"), (92, "15.49"), (64, "17.99")] {
        pay(&pool, &h, days, qty, None).await;
    }
    pay(&pool, &h, 70, "210.00", None).await;
    let last = pay(&pool, &h, 36, "17.99", None).await;
    let r = h
        .send(
            &pool,
            "GET",
            &format!("{PATH}/draft?transaction_id={last}"),
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let mut new = r.body;
    let payments = new.as_object_mut().unwrap().remove("payments").unwrap();
    assert_eq!(payments.as_array().unwrap().len(), 4, "{payments}");
    assert_eq!(
        new,
        json!({
            "name": "Store", "kind": "expense", "commodity_id": h.usd, "amount": "17.99",
            "rule": "FREQ=WEEKLY;INTERVAL=4", "first_due": ago(120),
            "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.household,
        })
    );

    new["match_past"] = true.into();
    // A closed month takes it: no money moves.
    let month = ago(120).to_string()[..7].to_owned();
    let stipends = json!({ "stipends": [{ "party_id": h.alex, "amount": "0" }] });
    h.put_params(&pool, &month, stipends).await;
    let r = h.post_month(&pool, &month, "close").await;
    assert!(r.status.is_success(), "{}", r.body);
    let store = add(&pool, &h.t, PATH, new).await;
    let r = one(&pool, &h, &store).await;
    assert_eq!(
        dues(&r)[..4],
        [
            due("paid", "15.49", Some("15.49")),
            due("paid", "15.49", Some("15.49")),
            due("paid", "15.49", Some("17.99")),
            due("paid", "17.99", Some("17.99")),
        ]
    );
    let again = h
        .send(
            &pool,
            "GET",
            &format!("{PATH}/draft?transaction_id={last}"),
            None,
        )
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);

    // Undone, with what it matched; so is deleting it.
    let undo = async || {
        let r = h.send(&pool, "GET", "/api/v1/history", None).await;
        let op = &r.body["items"][0];
        assert_eq!(op["undoable"], json!(true), "{op}");
        let path = format!("/api/v1/history/{}/undo", op["id"]);
        let r = h.send(&pool, "POST", &path, None).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    };
    let r = change(&pool, &h, "DELETE", &format!("{PATH}/{store}"), json!({})).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(h.totals(&pool, "recurring=true").await, json!([]));
    undo().await;
    let r = one(&pool, &h, &store).await;
    assert_eq!(dues(&r)[3], due("paid", "17.99", Some("17.99")));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn creating_one_is_undone(pool: PgPool) {
    let h = H::new(&pool).await;
    pay(&pool, &h, 32, "15.49", None).await;
    let mut new = video(&h, 60);
    new["match_past"] = true.into();
    let video = add(&pool, &h.t, PATH, new).await;
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await;
    let path = format!("/api/v1/history/{}/undo", ops.body["items"][0]["id"]);
    // Something pays it since.
    let later = pay(&pool, &h, 4, "15.49", Some(&video)).await;
    let r = h.send(&pool, "POST", &path, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let t = format!("/api/v1/transactions/{later}");
    change(&pool, &h, "DELETE", &t, json!({})).await;
    let r = h.send(&pool, "POST", &path, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(one(&pool, &h, &video).await.status, StatusCode::NOT_FOUND);
    assert_eq!(h.totals(&pool, "recurring=true").await, json!([]));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_set_with_one_paid_at_several_prices_is_undone(pool: PgPool) {
    let h = H::new(&pool).await;
    for (days, qty) in [(120, "15.49"), (92, "15.49"), (64, "17.99"), (36, "17.99")] {
        pay(&pool, &h, days, qty, None).await;
    }
    let set = Set::new(&pool, &h).await;
    let item = id();
    let mut new = video(&h, 120);
    new["rule"] = "FREQ=WEEKLY;INTERVAL=4".into();
    new["amount"] = "17.99".into();
    new["match_past"] = true.into();
    set.edit(json!([create("recurring", &item, &new)])).await;
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = one(&pool, &h, &item).await;
    let amounts = r.body["amounts"].as_array().unwrap();
    assert!(amounts.len() > 1, "{}", r.body);

    let ops = h.send(&pool, "GET", "/api/v1/history", None).await;
    let path = format!("/api/v1/history/{}/undo", ops.body["items"][0]["id"]);
    // Edited since: that's never lost.
    let rename = json!({ "name": "Films" });
    let url = format!("{PATH}/{item}");
    let r = change(&pool, &h, "PATCH", &url, rename).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = h.send(&pool, "POST", &path, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let back = json!({ "name": "Video" });
    change(&pool, &h, "PATCH", &url, back).await;
    let r = h.send(&pool, "POST", &path, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(one(&pool, &h, &item).await.status, StatusCode::NOT_FOUND);
    assert_eq!(h.totals(&pool, "recurring=true").await, json!([]));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn by_period(pool: PgPool) {
    let h = H::new(&pool).await;
    let video = add(&pool, &h.t, PATH, video(&h, 60)).await;
    let salary = json!({
        "name": "Salary", "kind": "income", "commodity_id": h.usd, "amount": "3000.00",
        "rule": "FREQ=MONTHLY", "first_due": ago(-10), "ends": ago(-20),
    });
    let salary = add(&pool, &h.t, PATH, salary).await;
    pay(&pool, &h, 60, "17.99", Some(&video)).await;
    pay(&pool, &h, 60, "100.00", None).await;
    let path = format!(
        "/api/v1/reports/recurring?from={}&to={}&bucket=year",
        ago(400),
        ago(-400)
    );
    let r = h.send(&pool, "GET", &path, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let sum = |kind: &str, field: &str| -> rust_decimal::Decimal {
        let all = r.body["periods"].as_array().unwrap().iter();
        all.filter(|p| p["kind"] == kind)
            .map(|p| {
                p[field]
                    .as_str()
                    .unwrap()
                    .parse::<rust_decimal::Decimal>()
                    .unwrap()
            })
            .sum()
    };
    let is = |d: rust_decimal::Decimal, s: &str| assert_eq!(d, s.parse().unwrap());
    is(sum("expense", "paid"), "17.99");
    is(sum("income", "expected"), "3000.00");
    is(sum("income", "paid"), "0");
    let dues = r.body["dues"].as_array().unwrap();
    let salaries: Vec<_> = dues
        .iter()
        .filter(|d| d["recurring_id"] == json!(salary))
        .collect();
    assert_eq!(salaries.len(), 1);
    // Due every four weeks from 60 days ago to 400 from now: the first as
    // set, the rest as last paid.
    let videos = dues.len() - 1;
    let expected = rust_decimal::Decimal::new(1799, 2) * rust_decimal::Decimal::from(videos - 1);
    assert_eq!(
        sum("expense", "expected"),
        expected + rust_decimal::Decimal::new(1549, 2)
    );

    let query =
        json!({ "kinds": ["expense"], "group_by": ["recurring"], "recurring_ids": [null, video] });
    let r = h.send(&pool, "POST", "/api/v1/query", Some(query)).await;
    let rows = r.body["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(
        (&rows[0]["recurring_id"], &rows[0]["amount"]),
        (&Value::Null, &json!("-100.00"))
    );
    assert_eq!(
        (&rows[1]["recurring_id"], &rows[1]["amount"]),
        (&json!(video), &json!("-17.99"))
    );
}

async fn rows(pool: &PgPool, h: &H, set: &Set<'_>) -> Vec<Value> {
    let r = h
        .send(pool, "GET", &format!("{}/rows", set.path), None)
        .await;
    r.body["items"].as_array().unwrap().clone()
}

fn line(days: i64, text: &str, amount: &str) -> String {
    let d = ago(days);
    format!(
        "{:02}/{:02}/{},{text},{amount}\n",
        u8::from(d.month()),
        d.day(),
        d.year()
    )
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn staging_suggests_what_a_row_pays(pool: PgPool) {
    let h = H::new(&pool).await;
    let video = add(&pool, &h.t, PATH, video(&h, 88)).await;
    // Due 88, 60, 32 and 4 days ago.
    for days in [88, 60, 32] {
        pay(&pool, &h, days, "15.49", Some(&video)).await;
    }
    let file = [
        line(3, "VIDEO.COM", "-15.49"),
        // Another for the same due date: which one is yours to say. And a refund.
        line(2, "VIDEO.COM", "-15.49"),
        line(2, "VIDEO.COM", "15.49"),
        line(2, "BAKERY", "-15.49"),
    ];
    let set = Set::file(&pool, &h, &h.alex_credit, &file.concat()).await;
    let all = rows(&pool, &h, &set).await;
    let which: Vec<&Value> = all.iter().map(|r| &r["recurring_id"]).collect();
    assert_eq!(
        which,
        [&json!(video), &json!(video), &Value::Null, &Value::Null],
        "{all:?}"
    );
    let s = all[0]["suggestions"].as_array().unwrap();
    let s = s.iter().find(|s| s["label"] == "recurring").unwrap();
    assert_eq!(s["suggester"]["name"], suggest_local_ai::in_use().name());
    // No row lacks one.
    assert!(all.iter().all(|r| {
        !r["missing"]
            .as_array()
            .unwrap()
            .contains(&json!("recurring"))
    }));

    // Yours: the second one, not the first. Not the refund.
    let labels =
        json!({ "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.alex });
    let with = |i: usize, extra: &Value| {
        let mut set = labels.clone();
        for (k, v) in extra.as_object().unwrap() {
            set[k] = v.clone();
        }
        json!({ "statement": 0, "position": all[i]["position"], "set": set })
    };
    let r = set
        .send(
            "PATCH",
            "",
            json!({ "rows": [with(2, &json!({ "recurring_id": video }))] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    let edits = json!({ "rows": [
        with(0, &json!({ "recurring_id": null })),
        with(1, &json!({ "recurring_id": video })),
        with(2, &json!({})),
        with(3, &json!({ "splits": [
            { "amount": "10.00", "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.alex },
            { "amount": "5.49", "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.alex, "recurring_id": video },
        ] })),
    ] });
    let r = set.send("PATCH", "", edits).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let all = rows(&pool, &h, &set).await;
    assert_eq!(all[0].get("recurring_id"), None);
    assert_eq!(all[0]["chosen"].as_array().unwrap().len(), 4);
    assert_eq!(all[1]["recurring_id"], json!(video));
    assert_eq!(all[3]["splits"][1]["recurring_id"], json!(video));
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let q = format!("recurring_id={video}&from={}", ago(3));
    assert_eq!(h.totals(&pool, &q).await, h.usd_total(&json!("-20.98")));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn what_a_row_pays_is_learned_from_the_past(pool: PgPool) {
    let h = H::new(&pool).await;
    // Enough matches to know how good a guess is.
    let mut names = Vec::new();
    for (name, qty) in [
        ("WATER CO", "31.00"),
        ("GYM CLUB", "45.00"),
        ("PHONE INC", "60.00"),
    ] {
        let mut new = video(&h, 228);
        (new["name"], new["amount"]) = (json!(name), json!(qty));
        new.as_object_mut().unwrap().remove("counterparty_id");
        let item = add(&pool, &h.t, PATH, new).await;
        for n in 0..8 {
            let split = json!({
                "from": h.leg(h.acct(&h.alex_credit), qty), "to": h.leg(("counterparty_id", &h.store), qty),
                "purpose_id": h.household, "category_id": h.shopping, "recurring_id": item,
            });
            let body = json!({ "date": ago(228 - 28 * n), "description": name, "splits": [split] });
            let r = h
                .send(&pool, "POST", "/api/v1/transactions", Some(body))
                .await;
            assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        }
        names.push(item);
    }
    let set = Set::file(&pool, &h, &h.alex_credit, &line(4, "GYM CLUB", "-45.00")).await;
    let row = &rows(&pool, &h, &set).await[0];
    assert_eq!(row["recurring_id"], json!(names[1]), "{row}");
    let by = |label: &str| {
        let all = row["suggestions"].as_array().unwrap();
        let s = all.iter().find(|s| s["label"] == label).unwrap();
        (s["suggester"]["name"].clone(), s["confident"].clone())
    };
    assert_eq!(
        by("recurring"),
        (json!(suggest_local_ai::in_use().name()), json!(true))
    );
    assert_eq!(
        by("category"),
        (json!(suggest_local_ai::in_use().name()), json!(true))
    );
    assert_eq!(row["purpose_id"], json!(h.household));

    // At another price it's still that.
    let set = Set::file(&pool, &h, &h.alex_credit, &line(3, "GYM CLUB", "-49.00")).await;
    let row = &rows(&pool, &h, &set).await[0];
    assert_eq!(row["recurring_id"], json!(names[1]), "{row}");
    assert_eq!(row["state"], "unconfirmed");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn staged_with_what_it_needs(pool: PgPool) {
    let h = H::new(&pool).await;
    let past = pay(&pool, &h, 60, "15.49", None).await;
    let other = pay(&pool, &h, 32, "15.49", None).await;
    let set = Set::new(&pool, &h).await;
    let (video_id, streaming) = (id(), id());
    let mut new = video(&h, 60);
    new["match_past"] = true.into();
    new["category_id"] = json!(streaming);
    set.edit(json!([
        create("category", &streaming, &json!({ "name": "Streaming" })),
        create("recurring", &video_id, &new),
        // It's matched last: the set's own edits don't get in its way.
        update("transaction", &past, &json!({ "notes": "the first" })),
    ]))
    .await;
    let changes = set.changes().await;
    let staged = changes.iter().find(|c| c["entity"] == "recurring").unwrap();
    assert_eq!(staged["after"]["name"], "Video", "{staged}");
    assert_eq!(staged["state"], "ready");
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let q = format!("recurring_id={video_id}");
    assert_eq!(h.totals(&pool, &q).await, h.usd_total(&json!("-30.98")));

    let undo = async || {
        let r = h.send(&pool, "GET", "/api/v1/history", None).await;
        let path = format!("/api/v1/history/{}/undo", r.body["items"][0]["id"]);
        h.send(&pool, "POST", &path, None).await
    };
    // Deleted and edited in a set, and all of it back.
    let set = Set::new(&pool, &h).await;
    set.edit(json!([
        update("transaction", &other, &json!({ "notes": "the second" })),
        delete("recurring", &video_id),
    ]))
    .await;
    assert_eq!(set.commit().await.status, StatusCode::OK);
    assert_eq!(
        one(&pool, &h, &video_id).await.status,
        StatusCode::NOT_FOUND
    );
    let r = undo().await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(h.totals(&pool, &q).await, h.usd_total(&json!("-30.98")));

    // An edit comes back too, what was empty included.
    let set = Set::new(&pool, &h).await;
    let amount = json!({ "from": ago(60), "amount": "20.00" });
    let edit = json!({ "ends": ago(-90), "amounts": [amount] });
    set.edit(json!([update("recurring", &video_id, &edit)]))
        .await;
    let before = one(&pool, &h, &video_id).await.body;
    assert_eq!(set.commit().await.status, StatusCode::OK);
    let after = one(&pool, &h, &video_id).await.body;
    assert_eq!(after["amounts"], json!([amount]));
    let r = undo().await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(one(&pool, &h, &video_id).await.body, before);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn when_a_rule_makes_it_due(pool: PgPool) {
    let h = H::new(&pool).await;
    let dates = async |rule: &str| {
        let path = format!("{PATH}/dates?first_due=2027-01-01&rule={rule}");
        h.send(&pool, "GET", &path, None).await
    };
    let r = dates("FREQ=MONTHLY;INTERVAL=2;BYDAY=%2B1FR").await;
    let first = &r.body["dates"].as_array().unwrap()[..3];
    assert_eq!(first, ["2027-01-01", "2027-03-05", "2027-05-07"]);
    let r = dates("FREQ=MONTHLY;BYDAY=MO;BYSETPOS=9").await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.body["detail"], "rule: it's never due");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn one_that_ends_can_share_its_name(pool: PgPool) {
    let h = H::new(&pool).await;
    let old = add(&pool, &h.t, PATH, video(&h, 60)).await;
    let r = h.send(&pool, "POST", PATH, Some(video(&h, 0))).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let end = json!({ "ends": ago(10) });
    change(&pool, &h, "PATCH", &format!("{PATH}/{old}"), end).await;
    add(&pool, &h.t, PATH, video(&h, 0)).await;
}
