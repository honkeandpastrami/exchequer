//! `/api/v1/balance-checks` (design §7.1): statuses, verified-through dates,
//! the sign convention for cards, and candidates for an open check.
//! Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::call;
use common::household::H;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn check(h: &H, pool: &PgPool, body: Value) -> Value {
    let r = h
        .send(pool, "POST", "/api/v1/balance-checks", Some(body.clone()))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{body}: {}", r.body);
    r.body
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn checks_and_candidates(pool: PgPool) {
    let h = H::new(&pool).await;
    let store = ("counterparty_id", h.store.as_str());
    let salary = h
        .tx(
            &pool,
            "2026-10-01",
            store,
            h.acct(&h.alex_checking),
            "1000.00",
            json!({ "purpose_id": h.alex, "category_id": h.shopping }),
        )
        .await;
    assert_eq!(salary.status, StatusCode::CREATED, "{}", salary.body);
    for (date, qty) in [
        ("2026-10-03", "47.30"),
        ("2026-10-04", "47.30"),
        ("2026-10-05", "12.00"),
    ] {
        h.tx(
            &pool,
            date,
            h.acct(&h.alex_checking),
            store,
            qty,
            json!({ "purpose_id": h.alex, "category_id": h.shopping }),
        )
        .await;
    }

    // The bank agreed on the 1st: verified through then.
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-01", "amount": "1000" }),
    )
    .await;
    assert_eq!(c["status"], "matches");
    assert_eq!(c["ledger"], "1000.00");
    assert_eq!(c["amount"], "1000.00");
    assert_eq!(c["commodity_id"], json!(h.usd), "USD by default");
    assert_eq!(c["verified_through"], "2026-10-01");
    assert!(c.get("candidates").is_none());

    // On the 11th the bank shows 940.70, the ledger 893.40: the 47.30
    // charge was recorded twice.
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-11", "amount": "940.70" }),
    )
    .await;
    assert_eq!(c["status"], "open");
    assert_eq!(c["ledger"], "893.40");
    assert_eq!(c["difference"], "-47.30");
    assert_eq!(c["verified_through"], "2026-10-01");
    assert_eq!(c["searched_after"], "2026-10-01");
    let candidates = c["candidates"].as_array().unwrap();
    assert_eq!(candidates[0]["reason"], "duplicate_pair");
    assert_eq!(candidates[0]["splits"].as_array().unwrap().len(), 2);

    // Listing shows both, newest first, without candidates; GET one has them.
    let r = h
        .send(
            &pool,
            "GET",
            &format!("/api/v1/balance-checks?account_id={}", h.alex_checking),
            None,
        )
        .await;
    let items = r.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["date"], "2026-10-11");
    assert!(items[0].get("candidates").is_none());
    let path = format!("/api/v1/balance-checks/{}", c["id"].as_str().unwrap());
    let r = h.send(&pool, "GET", &path, None).await;
    assert!(r.body["candidates"].is_array());

    // Fix the ledger (delete the duplicate): the same check now matches.
    let dup = &candidates[0]["splits"][1]["transaction_id"];
    let tx_path = format!("/api/v1/transactions/{}", dup.as_str().unwrap());
    let etag = h.send(&pool, "GET", &tx_path, None).await.etag();
    let r = call(&pool, "DELETE", &tx_path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = h.send(&pool, "GET", &path, None).await;
    assert_eq!(r.body["status"], "matches");
    assert_eq!(r.body["verified_through"], "2026-10-11");

    // Delete the check.
    let r = call(&pool, "DELETE", &path)
        .token(&h.t)
        .if_match(&r.etag())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        h.send(&pool, "GET", &path, None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn postings_near_the_day_resolve_a_check(pool: PgPool) {
    let h = H::new(&pool).await;
    let store = ("counterparty_id", h.store.as_str());
    let shop = json!({ "purpose_id": h.alex, "category_id": h.shopping });
    for (date, qty) in [("2026-10-05", "40.00"), ("2026-10-08", "25.00")] {
        h.tx(
            &pool,
            date,
            h.acct(&h.alex_credit),
            store,
            qty,
            shop.clone(),
        )
        .await;
    }

    // The bank's figure for the 8th leaves out that day's 25.00 charge.
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_credit, "date": "2026-10-08", "amount": "40.00" }),
    )
    .await;
    assert_eq!(c["status"], "resolved", "{c}");
    assert_eq!(c["difference"], "25.00");
    assert_eq!(c["verified_through"], "2026-10-08");
    assert_eq!(c["shifted"].as_array().unwrap().len(), 1);
    assert!(c.get("candidates").is_none());

    // Nothing near the 20th accounts for 1.00.
    let open = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_credit, "date": "2026-10-20", "amount": "66.00" }),
    )
    .await;
    assert_eq!(open["status"], "open", "{open}");
    assert_eq!(open["verified_through"], "2026-10-08");

    // Only the open one is listed as open.
    let r = h
        .send(&pool, "GET", "/api/v1/balance-checks?open=true", None)
        .await;
    let items = r.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{}", r.body);
    assert_eq!(items[0]["id"], open["id"]);

    // A charge the bank had on the 20th, recorded late, resolves it.
    h.tx(
        &pool,
        "2026-10-21",
        h.acct(&h.alex_credit),
        store,
        "1.00",
        shop,
    )
    .await;
    let path = format!("/api/v1/balance-checks/{}", open["id"].as_str().unwrap());
    assert_eq!(
        h.send(&pool, "GET", &path, None).await.body["status"],
        "resolved"
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn reconcile_and_undo(pool: PgPool) {
    let h = H::new(&pool).await;
    let path = |c: &Value, rest: &str| {
        format!("/api/v1/balance-checks/{}{rest}", c["id"].as_str().unwrap())
    };
    let reconcile = |c: Value, difference: &str| {
        let (h, pool, url) = (&h, &pool, path(&c, "/reconcile"));
        let body = json!({ "difference": difference });
        async move { h.send(pool, "POST", &url, Some(body)).await }
    };
    // The adjustment a reconciled check lists.
    let adjustment = |c: &Value| {
        let (h, pool) = (&h, &pool);
        let t = c["reconciled"][0]["transaction_id"]
            .as_str()
            .unwrap()
            .to_owned();
        async move {
            h.send(pool, "GET", &format!("/api/v1/transactions/{t}"), None)
                .await
                .body["adjustment"]
                .clone()
        }
    };

    // A bank account: the bank has 0.05 more than the ledger.
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-10", "amount": "0.05" }),
    )
    .await;
    assert_eq!(c["status"], "open", "{c}");
    assert_eq!(c["difference"], "-0.05");
    assert_eq!(c["reconciled"], json!([]));

    // The difference shown must still be the difference.
    let r = reconcile(c.clone(), "-0.06").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    let r = reconcile(c.clone(), "-0.05").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["status"], "matches");
    assert_eq!(r.body["ledger"], "0.05");
    let s = adjustment(&r.body).await;
    assert_eq!(
        s,
        json!({ "type": "reconciliation", "account_id": h.alex_checking,
                "commodity_id": h.usd, "amount": "0.05" })
    );

    // Only an open check is reconciled.
    let r = reconcile(c.clone(), "0.00").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    // Undo deletes it; the check is open again, with nothing to undo.
    let undo = path(&c, "/reconcile");
    let r = h.send(&pool, "DELETE", &undo, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["status"], "open");
    assert_eq!(r.body["reconciled"], json!([]));
    let r = h.send(&pool, "DELETE", &undo, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    // A later check that matches would no longer match.
    check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-12", "amount": "0.00" }),
    )
    .await;
    let r = reconcile(c, "-0.05").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);

    // A card: the bank shows 0.05 more owed.
    h.tx(
        &pool,
        "2026-10-05",
        h.acct(&h.alex_credit),
        ("counterparty_id", h.store.as_str()),
        "40.00",
        json!({ "purpose_id": h.alex, "category_id": h.shopping }),
    )
    .await;
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_credit, "date": "2026-10-20", "amount": "40.05" }),
    )
    .await;
    assert_eq!(c["status"], "open", "{c}");
    let r = reconcile(c, "-0.05").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["status"], "matches");
    let s = adjustment(&r.body).await;
    assert_eq!(s["account_id"], h.alex_credit.as_str(), "{s}");
    assert_eq!(s["amount"], "-0.05", "{s}");

    // An adjustment is never what the bank counted on another day: a check
    // the day before, off by its amount, stays open.
    let before = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_credit, "date": "2026-10-19", "amount": "40.05" }),
    )
    .await;
    assert_eq!(before["status"], "open", "{before}");

    // Nothing is reconciled or undone in a closed month; undoing doesn't
    // break a later check.
    let early = check(
        &h,
        &pool,
        json!({ "account_id": h.joint_savings, "date": "2026-05-10", "amount": "1.00" }),
    )
    .await;
    let r = reconcile(early.clone(), "-1.00").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let later = check(
        &h,
        &pool,
        json!({ "account_id": h.joint_savings, "date": "2026-05-12", "amount": "1.00" }),
    )
    .await;
    assert_eq!(later["status"], "matches", "{later}");
    let undo = path(&early, "/reconcile");
    let r = h.send(&pool, "DELETE", &undo, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let open = check(
        &h,
        &pool,
        json!({ "account_id": h.joint_savings, "date": "2026-05-15", "amount": "3.00" }),
    )
    .await;
    h.put_params(
        &pool,
        "2026-05",
        json!({ "stipends": [{ "party_id": h.alex, "amount": "0" }],
                "funders": [{ "business_id": h.studio, "funder_id": h.household }] }),
    )
    .await;
    assert_eq!(
        h.post_month(&pool, "2026-05", "close").await.status,
        StatusCode::OK
    );
    let r = reconcile(open, "-2.00").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(r.body["type"], "urn:exchequer:problem:month-closed");
    let later_path = path(&later, "");
    let etag = h.send(&pool, "GET", &later_path, None).await.etag();
    let r = call(&pool, "DELETE", &later_path)
        .token(&h.t)
        .header("If-Match", &etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let r = h.send(&pool, "DELETE", &undo, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(r.body["type"], "urn:exchequer:problem:month-closed");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn reconciling_twice_books_once(pool: PgPool) {
    let h = H::new(&pool).await;
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-10", "amount": "0.05" }),
    )
    .await;
    let url = format!(
        "/api/v1/balance-checks/{}/reconcile",
        c["id"].as_str().unwrap()
    );
    let body = json!({ "difference": "-0.05" });
    let post = |key: &str| {
        call(&pool, "POST", &url)
            .token(&h.t)
            .header("Idempotency-Key", key)
            .json(body.clone())
            .send()
    };
    let reconciled = |r: &common::Response| r.body["reconciled"].as_array().map(Vec::len);

    // Two at once: one books it, the other finds it done.
    let (a, b) = tokio::join!(post("first"), post("second"));
    let mut codes = [a.status, b.status];
    codes.sort();
    assert_eq!(
        codes,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{} {}",
        a.body,
        b.body
    );

    // A retry with the first key gets the first answer back.
    let first = if a.status == StatusCode::OK {
        "first"
    } else {
        "second"
    };
    let again = post(first).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    let got = h
        .send(&pool, "GET", &url.replace("/reconcile", ""), None)
        .await;
    assert_eq!(reconciled(&got), Some(1), "{}", got.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn cards_show_owed_as_positive(pool: PgPool) {
    let h = H::new(&pool).await;
    let store = ("counterparty_id", h.store.as_str());
    h.tx(
        &pool,
        "2026-10-02",
        h.acct(&h.alex_credit),
        store,
        "50.00",
        json!({ "purpose_id": h.alex, "category_id": h.shopping }),
    )
    .await;
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_credit, "commodity_id": h.usd,
                "date": "2026-10-11", "amount": "50.00" }),
    )
    .await;
    assert_eq!(c["status"], "matches", "{c}");
    assert_eq!(c["ledger"], "50.00");

    for bad in [
        json!({ "account_id": h.alex_credit, "commodity_id": h.usd, "amount": "1.001" }),
        json!({ "account_id": h.store, "commodity_id": h.usd, "amount": "1" }),
        json!({ "account_id": h.alex_credit, "commodity_id": h.usd, "amount": 1 }),
    ] {
        let r = h
            .send(&pool, "POST", "/api/v1/balance-checks", Some(bad.clone()))
            .await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            r.body
        );
    }
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn history_leaves_adjustments_to_the_check(pool: PgPool) {
    let h = H::new(&pool).await;
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-10", "amount": "0.05" }),
    )
    .await;
    let url = format!(
        "/api/v1/balance-checks/{}/reconcile",
        c["id"].as_str().unwrap()
    );
    let body = json!({ "difference": "-0.05" });
    let r = h.send(&pool, "POST", &url, Some(body)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = h.send(&pool, "DELETE", &url, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // Putting the adjustment back would skip the check's own rules.
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body["items"].clone();
    assert_eq!(ops[0]["undoable"], false, "{ops}");
    let undo = format!("/api/v1/history/{}/undo", ops[0]["id"]);
    let r = h.send(&pool, "POST", &undo, None).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
}

fn path(c: &Value) -> String {
    format!("/api/v1/balance-checks/{}", c["id"].as_str().unwrap())
}

/// A check with its difference reconciled.
async fn reconciled(h: &H, pool: &PgPool, account: &str, date: &str, amount: &str) -> Value {
    let c = check(
        h,
        pool,
        json!({ "account_id": account, "date": date, "amount": amount }),
    )
    .await;
    let r = h
        .send(
            pool,
            "POST",
            &format!("{}/reconcile", path(&c)),
            Some(json!({ "difference": c["difference"] })),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["status"], "matches");
    r.body
}

async fn delete(h: &H, pool: &PgPool, c: &Value) -> common::Response {
    let etag = h.send(pool, "GET", &path(c), None).await.etag();
    call(pool, "DELETE", path(c))
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await
}

async fn adjustment_status(h: &H, pool: &PgPool, c: &Value) -> StatusCode {
    let t = c["reconciled"][0]["transaction_id"].as_str().unwrap();
    h.send(pool, "GET", &format!("/api/v1/transactions/{t}"), None)
        .await
        .status
}

/// Undoes the newest operation in the history.
async fn undo_last(h: &H, pool: &PgPool) -> common::Response {
    let ops = h.send(pool, "GET", "/api/v1/history", None).await.body["items"].clone();
    assert_eq!(ops[0]["undoable"], true, "{ops}");
    h.send(
        pool,
        "POST",
        &format!("/api/v1/history/{}/undo", ops[0]["id"]),
        None,
    )
    .await
}

async fn close_may(h: &H, pool: &PgPool) {
    h.put_params(
        pool,
        "2026-05",
        json!({ "stipends": [{ "party_id": h.alex, "amount": "0" }],
                "funders": [{ "business_id": h.studio, "funder_id": h.household }] }),
    )
    .await;
    assert_eq!(
        h.post_month(pool, "2026-05", "close").await.status,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_check_is_deleted_with_its_reconciliation(pool: PgPool) {
    let h = H::new(&pool).await;
    let c = reconciled(&h, &pool, &h.alex_checking, "2026-10-10", "0.05").await;

    // Not while a later check relies on it.
    let later = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-12", "amount": "0.05" }),
    )
    .await;
    assert_eq!(later["status"], "matches");
    let r = delete(&h, &pool, &c).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(adjustment_status(&h, &pool, &c).await, StatusCode::OK);
    let r = delete(&h, &pool, &later).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);

    // Another resolved check of the day keeps the adjustment.
    let twin = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-10", "amount": "0.05" }),
    )
    .await;
    let r = delete(&h, &pool, &twin).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(adjustment_status(&h, &pool, &c).await, StatusCode::OK);

    // The last one takes it along, and History brings both back.
    let r = delete(&h, &pool, &c).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        adjustment_status(&h, &pool, &c).await,
        StatusCode::NOT_FOUND
    );
    let r = undo_last(&h, &pool).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let back = h.send(&pool, "GET", &path(&c), None).await.body;
    assert_eq!(back, c);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_deleted_reconciliation_comes_back_only_where_it_fits(pool: PgPool) {
    let h = H::new(&pool).await;
    let c = reconciled(&h, &pool, &h.alex_checking, "2026-05-10", "0.05").await;
    let gone = |c: Value| {
        let (h, pool) = (&h, &pool);
        async move {
            assert_eq!(
                h.send(pool, "GET", &path(&c), None).await.status,
                StatusCode::NOT_FOUND
            );
            assert_eq!(adjustment_status(h, pool, &c).await, StatusCode::NOT_FOUND);
        }
    };
    let r = delete(&h, &pool, &c).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);

    // A check of the same day, then a later one, resolved without it.
    for date in ["2026-05-10", "2026-05-20"] {
        let without = check(
            &h,
            &pool,
            json!({ "account_id": h.alex_checking, "date": date, "amount": "0.00" }),
        )
        .await;
        let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body["items"].clone();
        let op = ops
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["changes"].as_array().unwrap().len() == 2)
            .unwrap()["id"]
            .clone();
        let undo = format!("/api/v1/history/{op}/undo");
        let r = h.send(&pool, "POST", &undo, None).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
        gone(c.clone()).await;
        let r = delete(&h, &pool, &without).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    }

    // Nor in a closed month, where a reconciled check isn't deleted either.
    let kept = reconciled(&h, &pool, &h.joint_savings, "2026-05-10", "1.00").await;
    close_may(&h, &pool).await;
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body["items"].clone();
    let op = ops
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["changes"].as_array().unwrap().len() == 2)
        .unwrap()["id"]
        .clone();
    let undo = format!("/api/v1/history/{op}/undo");
    let r = h.send(&pool, "POST", &undo, None).await;
    assert_eq!(r.body["type"], "urn:exchequer:problem:month-closed");
    gone(c).await;
    let r = delete(&h, &pool, &kept).await;
    assert_eq!(r.body["type"], "urn:exchequer:problem:month-closed");
    assert_eq!(h.send(&pool, "GET", &path(&kept), None).await.body, kept);
}

/// Deleting a check never takes an expense along with its adjustment.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_expense_beside_the_reconciliation_stays(pool: PgPool) {
    let h = H::new(&pool).await;
    let store = ("counterparty_id", h.store.as_str());
    let mixed = h
        .send(
            &pool,
            "POST",
            "/api/v1/transactions",
            Some(
                json!({ "date": "2026-06-09", "description": "Mixed", "splits": [
                { "from": h.leg(h.acct(&h.alex_credit), "5.00"), "to": h.leg(store, "5.00"),
                  "purpose_id": h.alex, "category_id": h.shopping }] }),
            ),
        )
        .await;
    assert_eq!(mixed.status, StatusCode::CREATED, "{}", mixed.body);
    // The API makes no such transaction.
    sqlx::query(
        "INSERT INTO split (transaction_id, position, from_account_id, from_commodity_id,
             from_quantity, to_counterparty_id, to_commodity_id, to_quantity)
         SELECT s.transaction_id, 1, s.from_account_id, s.from_commodity_id, 1,
                c.id, s.to_commodity_id, 1
         FROM split s, counterparty c
         WHERE s.transaction_id = $1::uuid AND c.system = 'reconciliation'",
    )
    .bind(mixed.body["id"].as_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_credit, "date": "2026-06-09", "amount": "6.00" }),
    )
    .await;
    assert_eq!(c["status"], "matches", "{c}");
    let r = delete(&h, &pool, &c).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(adjustment_status(&h, &pool, &c).await, StatusCode::OK);
}
