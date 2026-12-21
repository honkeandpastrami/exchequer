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
    // The split a reconciled check lists.
    let adjustment = |c: &Value| {
        let (h, pool) = (&h, &pool);
        let t = c["reconciled"][0]["transaction_id"]
            .as_str()
            .unwrap()
            .to_owned();
        async move {
            h.send(pool, "GET", &format!("/api/v1/transactions/{t}"), None)
                .await
                .body["splits"][0]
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
    assert_eq!(s["to"]["account_id"], h.alex_checking.as_str(), "{s}");
    assert_eq!(s["from"]["quantity"], "0.05");
    assert!(s["purpose_id"].is_null() && s["category_id"].is_null());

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
    assert_eq!(s["from"]["account_id"], h.alex_credit.as_str(), "{s}");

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
async fn adjustments_are_not_entered_by_hand(pool: PgPool) {
    let h = H::new(&pool).await;
    let system = |name: &str| {
        let (pool, name) = (&pool, name.to_owned());
        async move {
            sqlx::query_scalar::<_, String>("SELECT id::text FROM counterparty WHERE system = $1")
                .bind(name)
                .fetch_one(pool)
                .await
                .unwrap()
        }
    };
    let opening = system("opening_balances").await;
    let reconciliation = system("reconciliation").await;
    let refused = |r: &common::Response| {
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        assert!(
            r.body["type"].as_str().unwrap().ends_with(":adjustment"),
            "{}",
            r.body
        );
    };

    // Neither system counterparty takes a transaction by hand.
    for c in [&opening, &reconciliation] {
        let side = ("counterparty_id", c.as_str());
        refused(
            &h.tx(
                &pool,
                "2026-10-01",
                side,
                h.acct(&h.alex_checking),
                "5.00",
                json!({}),
            )
            .await,
        );
    }

    // Reconciling makes one; it can't be edited or deleted as a transaction.
    let c = check(
        &h,
        &pool,
        json!({ "account_id": h.alex_checking, "date": "2026-10-10", "amount": "0.05" }),
    )
    .await;
    let id = c["id"].as_str().unwrap();
    let r = h
        .send(
            &pool,
            "POST",
            &format!("/api/v1/balance-checks/{id}/reconcile"),
            Some(json!({ "difference": "-0.05" })),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let t = r.body["reconciled"][0]["transaction_id"].as_str().unwrap();
    let url = format!("/api/v1/transactions/{t}");
    let got = h.send(&pool, "GET", &url, None).await;
    let mut edited = got.body.clone();
    edited["description"] = json!("y");
    for k in ["id", "import_batch_id"] {
        edited.as_object_mut().unwrap().remove(k);
    }
    for s in edited["splits"].as_array_mut().unwrap() {
        s.as_object_mut().unwrap().remove("kind");
    }
    let r = call(&pool, "PUT", &url)
        .token(&h.t)
        .if_match(&got.etag())
        .json(edited)
        .send()
        .await;
    refused(&r);
    let r = call(&pool, "DELETE", &url)
        .token(&h.t)
        .if_match(&got.etag())
        .send()
        .await;
    refused(&r);

    // Undoing the reconcile removes it, and History can't put it back.
    let r = h
        .send(
            &pool,
            "DELETE",
            &format!("/api/v1/balance-checks/{id}/reconcile"),
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body["items"].clone();
    assert_eq!(ops[0]["undoable"], false, "{ops}");
    let r = h
        .send(
            &pool,
            "POST",
            &format!("/api/v1/history/{}/undo", ops[0]["id"]),
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);

    // A migration's batch takes an opening balance, and can remove it.
    let batch = h
        .send(
            &pool,
            "POST",
            "/api/v1/import-batches",
            Some(json!({ "kind": "migration" })),
        )
        .await
        .id();
    let side = ("counterparty_id", opening.as_str());
    let split =
        json!({ "from": h.leg(side, "5.00"), "to": h.leg(h.acct(&h.alex_checking), "5.00") });
    let r = h
        .send(
            &pool,
            "POST",
            "/api/v1/transactions",
            Some(
                json!({ "date": "2026-10-01", "description": "Opening balance",
                         "import_batch_id": batch, "splits": [split] }),
            ),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let r = call(&pool, "DELETE", format!("/api/v1/transactions/{}", r.id()))
        .token(&h.t)
        .if_match(&r.etag())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
}
