//! Opening balances (design §3.1): set and corrected with the account, what
//! refuses a change, and what becomes of those once entered as transactions.
//! Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::household::{H, create};
use common::{Response, call};
use serde_json::{Value, json};
use sqlx::PgPool;

fn opening(h: &H, date: &str, amount: &str) -> Value {
    json!({ "commodity_id": h.usd, "date": date, "amount": amount })
}

async fn patch(h: &H, pool: &PgPool, account: &str, body: Value) -> Response {
    let path = format!("/api/v1/accounts/{account}");
    let etag = h.send(pool, "GET", &path, None).await.etag();
    call(pool, "PATCH", &path)
        .token(&h.t)
        .if_match(&etag)
        .json(body)
        .send()
        .await
}

async fn open(h: &H, pool: &PgPool, account: &str, list: Value) -> Response {
    patch(h, pool, account, json!({ "opening_balances": list })).await
}

async fn delete(h: &H, pool: &PgPool, path: &str) -> Response {
    let etag = h.send(pool, "GET", path, None).await.etag();
    call(pool, "DELETE", path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await
}

/// The account's opening balances, as the API shows them.
async fn openings(h: &H, pool: &PgPool, account: &str) -> Value {
    let path = format!("/api/v1/accounts/{account}");
    h.send(pool, "GET", &path, None).await.body["opening_balances"].clone()
}

/// What the ledger holds on a day, from a throwaway check.
async fn balance(h: &H, pool: &PgPool, account: &str, date: &str) -> String {
    let c = check(h, pool, account, date, "0.01").await;
    let path = format!("/api/v1/balance-checks/{}", c["id"].as_str().unwrap());
    assert_eq!(delete(h, pool, &path).await.status, StatusCode::NO_CONTENT);
    c["ledger"].as_str().unwrap().to_owned()
}

async fn check(h: &H, pool: &PgPool, account: &str, date: &str, amount: &str) -> Value {
    let body = json!({ "account_id": account, "date": date, "amount": amount });
    let r = h
        .send(pool, "POST", "/api/v1/balance-checks", Some(body))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.body
}

async fn spend(h: &H, pool: &PgPool, account: &str, date: &str, qty: &str) {
    let r = h
        .tx(
            pool,
            date,
            h.acct(account),
            ("counterparty_id", &h.store),
            qty,
            json!({ "purpose_id": h.alex, "category_id": h.shopping }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
}

async fn system(pool: &PgPool, name: &str) -> String {
    sqlx::query_scalar("SELECT id::text FROM counterparty WHERE system = $1")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn set_with_the_account_and_corrected_on_its_date(pool: PgPool) {
    let h = H::new(&pool).await;
    let eur = create(
        &pool,
        &h.t,
        "/api/v1/commodities",
        json!({ "code": "EUR", "kind": "fiat", "precision": 2 }),
    )
    .await;
    let euros = json!({ "commodity_id": eur, "date": "2026-02-01", "amount": "7" });
    let card = create(
        &pool,
        &h.t,
        "/api/v1/accounts",
        json!({ "name": "Card", "kind": "credit_card", "owner_id": h.alex,
                "opening_balances": [euros, opening(&h, "2026-01-01", "100")] }),
    )
    .await;

    // Oldest first, as the bank shows them: 100.00 owed.
    let mut euros = euros;
    euros["amount"] = json!("7.00");
    assert_eq!(
        openings(&h, &pool, &card).await,
        json!([opening(&h, "2026-01-01", "100.00"), euros])
    );
    let listed = h.send(&pool, "GET", "/api/v1/accounts", None).await;
    let listed = listed.body["items"].as_array().unwrap().clone();
    let listed = listed.iter().find(|a| a["id"] == json!(card)).unwrap();
    assert_eq!(listed["opening_balances"].as_array().unwrap().len(), 2);
    // On the card alone, money owed counting against it.
    let txs = h
        .send(
            &pool,
            "GET",
            &format!("/api/v1/transactions?account_id={card}"),
            None,
        )
        .await;
    let first = &txs.body["items"][1];
    assert_eq!(first["splits"], json!([]));
    assert_eq!(
        first["adjustment"],
        json!({ "type": "opening_balance", "account_id": card, "commodity_id": h.usd,
                "amount": "-100" })
    );

    // A correction shifts what follows, on the opening date.
    spend(&h, &pool, &card, "2026-01-10", "20.00").await;
    let fixed = json!([opening(&h, "2026-01-01", "90"), euros]);
    let r = open(&h, &pool, &card, fixed).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(balance(&h, &pool, &card, "2026-01-01").await, "90.00");
    assert_eq!(balance(&h, &pool, &card, "2026-01-10").await, "110.00");

    // Another change leaves them alone; a list without one removes it.
    let r = patch(&h, &pool, &card, json!({ "name": "Old card" })).await;
    assert_eq!(r.body["opening_balances"].as_array().unwrap().len(), 2);
    let r = open(&h, &pool, &card, json!([euros])).await;
    assert_eq!(r.body["opening_balances"], json!([euros]), "{}", r.body);
    assert_eq!(balance(&h, &pool, &card, "2026-01-10").await, "20.00");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn what_refuses_an_opening_balance(pool: PgPool) {
    let h = H::new(&pool).await;
    let a = h.alex_checking.as_str();
    let eur = create(
        &pool,
        &h.t,
        "/api/v1/commodities",
        json!({ "code": "EUR", "kind": "fiat", "precision": 2 }),
    )
    .await;
    spend(&h, &pool, a, "2026-03-10", "20.00").await;
    let mine = |date: &str, amount: &str| json!([opening(&h, date, amount)]);

    for (list, why) in [
        (mine("2026-03-11", "50"), "first transaction, on 2026-03-10"),
        // In any commodity, not just its own.
        (
            json!([{ "commodity_id": eur, "date": "2026-03-11", "amount": "50" }]),
            "first transaction, on 2026-03-10",
        ),
        (mine("2026-03-01", "0"), "is zero"),
        (mine("2026-03-01", "1.234"), "more decimals"),
        (
            json!([
                opening(&h, "2026-03-01", "1"),
                opening(&h, "2026-03-02", "1")
            ]),
            "one per commodity",
        ),
    ] {
        let r = open(&h, &pool, a, list).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        assert!(
            r.body["detail"].as_str().unwrap().contains(why),
            "{}",
            r.body
        );
    }
    // The first transaction's own day is fine.
    let r = open(&h, &pool, a, mine("2026-03-10", "50")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // A resolved check: the bank's word wins.
    let c = check(&h, &pool, a, "2026-04-01", "30.00").await;
    assert_eq!(c["status"], "matches");
    for list in [mine("2026-03-10", "51"), json!([])] {
        let r = open(&h, &pool, a, list).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains("2026-04-01"));
    }
    // An earlier date changes nothing the bank said.
    let r = open(&h, &pool, a, mine("2026-02-10", "50")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let path = format!("/api/v1/balance-checks/{}", c["id"].as_str().unwrap());
    delete(&h, &pool, &path).await;

    // A closed month: neither out of it nor into it.
    let params = json!({ "stipends": [{ "party_id": h.alex, "amount": "0" }],
                         "funders": [{ "business_id": h.studio, "funder_id": h.household }] });
    for month in ["2026-01", "2026-02"] {
        let r = h.put_params(&pool, month, params.clone()).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let r = h.post_month(&pool, month, "close").await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    for list in [
        mine("2026-02-10", "51"),
        mine("2026-03-01", "50"),
        json!([]),
    ] {
        let r = open(&h, &pool, a, list).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    }
    let r = open(&h, &pool, &h.joint_savings, mine("2026-01-05", "1")).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn no_client_enters_an_adjustment(pool: PgPool) {
    let h = H::new(&pool).await;
    let a = h.alex_checking.as_str();
    for name in ["opening_balances", "reconciliation"] {
        let with = system(&pool, name).await;
        let with = ("counterparty_id", with.as_str());
        for (from, to) in [(with, h.acct(a)), (h.acct(a), with)] {
            let r = h.tx(&pool, "2026-01-01", from, to, "5.00", json!({})).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        }
    }

    // Nor makes one of a transaction, nor changes or deletes one.
    open(&h, &pool, a, json!([opening(&h, "2026-01-01", "5")])).await;
    spend(&h, &pool, a, "2026-01-02", "1.00").await;
    let txs = h.send(&pool, "GET", "/api/v1/transactions", None).await;
    let (spent, opened) = (&txs.body["items"][0], &txs.body["items"][1]);
    let put = async |id: &Value, t: &Value| {
        let path = format!("/api/v1/transactions/{}", id.as_str().unwrap());
        let etag = h.send(&pool, "GET", &path, None).await.etag();
        let mut splits = t["splits"].clone();
        for s in splits.as_array_mut().unwrap() {
            s.as_object_mut().unwrap().remove("kind");
        }
        let body = json!({ "date": t["date"], "description": "New", "splits": splits });
        call(&pool, "PUT", &path)
            .token(&h.t)
            .if_match(&etag)
            .json(body)
            .send()
            .await
    };
    let mut moved = opened.clone();
    moved["date"] = json!("2026-01-02");
    let mut both = opened.clone();
    let split = spent["splits"][0].clone();
    both["splits"].as_array_mut().unwrap().push(split);
    for (id, t) in [
        (&spent["id"], opened),
        (&opened["id"], spent),
        (&opened["id"], &moved),
        (&opened["id"], &both),
    ] {
        let r = put(id, t).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    }
    let r = put(&opened["id"], opened).await;
    assert_eq!(r.status, StatusCode::OK, "its words can change: {}", r.body);
    assert_eq!(r.body["description"], "New");
    assert_eq!(r.body["adjustment"], opened["adjustment"]);
    assert_eq!(balance(&h, &pool, a, "2026-01-01").await, "5.00");
    let path = format!("/api/v1/transactions/{}", opened["id"].as_str().unwrap());
    let r = delete(&h, &pool, &path).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn history_undoes_a_change_and_a_deleted_account(pool: PgPool) {
    let h = H::new(&pool).await;
    let a = h.joint_savings.as_str();
    let first = json!([opening(&h, "2026-01-01", "5.00")]);
    let latest = async || {
        let r = h.send(&pool, "GET", "/api/v1/history", None).await;
        r.body["items"][0].clone()
    };
    let undo = async |op: &Value| {
        assert_eq!(op["undoable"], true, "{op}");
        let path = format!("/api/v1/history/{}/undo", op["id"]);
        h.send(&pool, "POST", &path, None).await
    };
    open(&h, &pool, a, first.clone()).await;

    // Changed, then removed: either comes back.
    for list in [json!([opening(&h, "2025-12-01", "50")]), json!([])] {
        let r = open(&h, &pool, a, list).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let r = undo(&latest().await).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
        assert_eq!(openings(&h, &pool, a).await, first);
        assert_eq!(balance(&h, &pool, a, "2026-01-01").await, "5.00");
    }

    // Not over a later change, nor from under a resolved check.
    open(&h, &pool, a, json!([opening(&h, "2026-01-01", "6")])).await;
    let op = latest().await;
    open(&h, &pool, a, json!([opening(&h, "2026-01-01", "7")])).await;
    let r = undo(&op).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let op = latest().await;
    let c = check(&h, &pool, a, "2026-01-05", "7").await;
    let r = undo(&op).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let path = format!("/api/v1/balance-checks/{}", c["id"].as_str().unwrap());
    delete(&h, &pool, &path).await;

    // An account's opening balance doesn't keep it from being deleted.
    let path = format!("/api/v1/accounts/{a}");
    let r = delete(&h, &pool, &path).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let r = undo(&latest().await).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        openings(&h, &pool, a).await,
        json!([opening(&h, "2026-01-01", "7.00")])
    );
    spend(&h, &pool, a, "2026-02-01", "1.00").await;
    let r = delete(&h, &pool, &path).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(openings(&h, &pool, a).await.as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_check_can_be_reconciled_as_it_is_recorded(pool: PgPool) {
    let h = H::new(&pool).await;
    let a = h.alex_checking.as_str();
    open(&h, &pool, a, json!([opening(&h, "2026-01-01", "100")])).await;
    // This would account for the difference; the caller says otherwise.
    spend(&h, &pool, a, "2026-01-09", "3.00").await;
    let post = async |date: &str, amount: &str, difference: &str| {
        let body = json!({ "account_id": a, "date": date, "amount": amount,
                           "reconcile": { "difference": difference } });
        h.send(&pool, "POST", "/api/v1/balance-checks", Some(body))
            .await
    };
    let r = post("2026-01-10", "100", "-2").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let r = post("2026-01-10", "100", "-3").await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(r.body["status"], "matches");
    assert_eq!(r.body["reconciled"].as_array().unwrap().len(), 1);
    assert_eq!(balance(&h, &pool, a, "2026-01-10").await, "100.00");

    let r = post("2026-01-10", "100", "0").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "nothing to do: {}", r.body);
    let r = post("2026-01-05", "99", "1").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "a later one: {}", r.body);
}

/// What the upgrade makes of a second opening balance is a reconciliation;
/// it can still be moved into the opening balance.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_reconciliation_moves_into_the_opening_balance(pool: PgPool) {
    let h = H::new(&pool).await;
    let a = h.alex_checking.as_str();
    open(&h, &pool, a, json!([opening(&h, "2026-01-01", "100")])).await;
    let body = json!({ "account_id": a, "date": "2026-02-01", "amount": "110",
                       "reconcile": { "difference": "-10" } });
    let made = h
        .send(&pool, "POST", "/api/v1/balance-checks", Some(body))
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let moved = json!([opening(&h, "2026-01-01", "110.00")]);

    // Its check is resolved: undo it first.
    let r = open(&h, &pool, a, moved.clone()).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let path = format!(
        "/api/v1/balance-checks/{}",
        made.body["id"].as_str().unwrap()
    );
    let r = h
        .send(&pool, "DELETE", &format!("{path}/reconcile"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = open(&h, &pool, a, moved.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    assert_eq!(openings(&h, &pool, a).await, moved);
    let c = h.send(&pool, "GET", &path, None).await.body;
    assert_eq!(c["status"], "matches", "the same balance that day: {c}");
    assert_eq!(c["reconciled"], json!([]));
    assert_eq!(balance(&h, &pool, a, "2026-01-01").await, "110.00");
}
