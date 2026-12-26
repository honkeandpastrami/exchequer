//! `/api/v1/history`: undoing an edit of a transaction and deletes of any
//! kind, with what went with them; what an undo refuses; the undo window.
//! Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::household::H;
use common::{Response, TESTER, call};
use serde_json::{Value, json};
use sqlx::PgPool;

/// A grocery run on Alex's card: `(id, etag)`.
async fn groceries(h: &H, pool: &PgPool, date: &str, qty: &str) -> (String, String) {
    let r = h
        .tx(
            pool,
            date,
            h.acct(&h.alex_credit),
            ("counterparty_id", &h.store),
            qty,
            json!({ "purpose_id": h.alex, "category_id": h.shopping }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    (r.id(), r.etag())
}

async fn history(h: &H, pool: &PgPool, query: &str) -> Vec<Value> {
    let r = h
        .send(pool, "GET", &format!("/api/v1/history{query}"), None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["undo_days"], 90);
    r.body["items"].as_array().unwrap().clone()
}

async fn undo(h: &H, pool: &PgPool, op: &Value) -> Response {
    h.send(pool, "POST", &format!("/api/v1/history/{op}/undo"), None)
        .await
}

async fn delete(h: &H, pool: &PgPool, path: &str) -> Response {
    let etag = h.send(pool, "GET", path, None).await.etag();
    call(pool, "DELETE", path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await
}

async fn edit(
    h: &H,
    pool: &PgPool,
    id: &str,
    etag: &str,
    description: &str,
    qty: &str,
) -> Response {
    let body = json!({ "date": "2026-03-20", "description": description, "splits": [{
        "from": h.leg(h.acct(&h.alex_credit), qty), "to": h.leg(("counterparty_id", &h.store), qty),
        "purpose_id": h.alex, "category_id": h.shopping }] });
    call(pool, "PUT", format!("/api/v1/transactions/{id}"))
        .token(&h.t)
        .if_match(etag)
        .json(body)
        .send()
        .await
}

fn amount(t: &Value) -> &str {
    t["splits"][0]["from"]["quantity"].as_str().unwrap()
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_edit_is_undone(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, v1) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    let path = format!("/api/v1/transactions/{id}");
    let r = edit(&h, &pool, &id, &v1, "Hardware", "12.50").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // Creating isn't in the history; the edit is, with before and after.
    let ops = history(&h, &pool, "").await;
    assert_eq!(ops.len(), 1, "{ops:?}");
    let op = &ops[0];
    assert_eq!(op["by"], TESTER);
    assert_eq!(op["undoable"], true);
    let change = &op["changes"][0];
    assert_eq!(
        (change["action"].as_str(), change["entity"].as_str()),
        (Some("update"), Some("transaction"))
    );
    assert_eq!(amount(&change["before"]), "80.00");
    assert_eq!(change["after"]["description"], "Hardware");

    let r = undo(&h, &pool, &op["id"]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let now = h.send(&pool, "GET", &path, None).await.body;
    assert_eq!(
        (
            now["date"].as_str(),
            now["description"].as_str(),
            amount(&now)
        ),
        (Some("2026-03-14"), Some("x"), "80.00")
    );

    // Once only. The undo is in the history too, and can be undone in turn.
    assert_eq!(
        undo(&h, &pool, &op["id"]).await.status,
        StatusCode::CONFLICT
    );
    let ops = history(&h, &pool, "").await;
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0]["undoes"], op["id"]);
    assert_eq!(ops[1]["undone"]["by"], TESTER);
    assert_eq!(ops[1]["undoable"], false);
    let r = undo(&h, &pool, &ops[0]["id"]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let now = h.send(&pool, "GET", &path, None).await.body;
    assert_eq!(now["description"], "Hardware");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_later_edit_is_never_lost(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, v1) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    let v2 = edit(&h, &pool, &id, &v1, "First", "1.00").await.etag();
    edit(&h, &pool, &id, &v2, "Second", "2.00").await;
    let ops = history(&h, &pool, &format!("?entity_id={id}")).await;
    assert_eq!(ops.len(), 2);
    let r = undo(&h, &pool, &ops[1]["id"]).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    // Newest first works.
    assert_eq!(
        undo(&h, &pool, &ops[0]["id"]).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        undo(&h, &pool, &ops[1]["id"]).await.status,
        StatusCode::NO_CONTENT
    );
    let now = h
        .send(&pool, "GET", &format!("/api/v1/transactions/{id}"), None)
        .await;
    assert_eq!(now.body["description"], "x");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_delete_is_undone_with_its_bank_rows(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, _) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    let path = format!("/api/v1/transactions/{id}");
    let before = h.send(&pool, "GET", &path, None).await.body;
    sqlx::query(
        "INSERT INTO import_fingerprint (account_id, fingerprint, transaction_id)
         VALUES ($1::uuid, 'row-1', $2::uuid)",
    )
    .bind(&h.alex_credit)
    .bind(&id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        delete(&h, &pool, &path).await.status,
        StatusCode::NO_CONTENT
    );

    let ops = history(&h, &pool, "").await;
    assert_eq!(ops[0]["changes"][0]["action"], "delete");
    assert_eq!(amount(&ops[0]["changes"][0]["before"]), "80.00");
    let r = undo(&h, &pool, &ops[0]["id"]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);

    // Exactly as it was: same ID and batch, its bank row linked again.
    let after = h.send(&pool, "GET", &path, None).await.body;
    assert_eq!(after, before);
    let rows = h
        .send(&pool, "GET", &format!("{path}/imported-rows"), None)
        .await;
    assert_eq!(rows.body[0]["fingerprint"], "row-1", "{}", rows.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_undone_batch_comes_back_whole(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, _) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    let path = format!("/api/v1/transactions/{id}");
    let batch = h.send(&pool, "GET", &path, None).await.body["import_batch_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let batch_path = format!("/api/v1/import-batches/{batch}");
    assert_eq!(
        delete(&h, &pool, &batch_path).await.status,
        StatusCode::NO_CONTENT
    );

    // One operation: the batch and its transactions.
    let ops = history(&h, &pool, "").await;
    assert_eq!(ops.len(), 1);
    let entities: Vec<&str> = ops[0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["entity"].as_str().unwrap())
        .collect();
    assert_eq!(entities, ["transaction", "import_batch"]);
    let r = undo(&h, &pool, &ops[0]["id"]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        h.send(&pool, "GET", &batch_path, None).await.body["transaction_count"],
        1
    );
    assert_eq!(
        h.send(&pool, "GET", &path, None).await.status,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn any_delete_is_undone(pool: PgPool) {
    let h = H::new(&pool).await;

    // A category nothing uses.
    let food =
        common::household::create(&pool, &h.t, "/api/v1/categories", json!({ "name": "Food" }))
            .await;
    let food_path = format!("/api/v1/categories/{food}");
    let before = h.send(&pool, "GET", &food_path, None).await.body;
    delete(&h, &pool, &food_path).await;
    let op = history(&h, &pool, "").await[0]["id"].clone();
    assert_eq!(undo(&h, &pool, &op).await.status, StatusCode::NO_CONTENT);
    assert_eq!(h.send(&pool, "GET", &food_path, None).await.body, before);

    // An account, with its numbers.
    let acct = common::household::create(
        &pool,
        &h.t,
        "/api/v1/accounts",
        json!({ "name": "Old card", "kind": "credit_card", "owner_id": h.alex }),
    )
    .await;
    let acct_path = format!("/api/v1/accounts/{acct}");
    let etag = h.send(&pool, "GET", &acct_path, None).await.etag();
    let r = call(&pool, "POST", format!("{acct_path}/numbers"))
        .token(&h.t)
        .if_match(&etag)
        .json(json!({ "number": "000123456789" }))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let number = r.body["numbers"][0]["id"].as_str().unwrap().to_owned();
    delete(&h, &pool, &acct_path).await;
    let op = history(&h, &pool, "").await[0]["id"].clone();
    assert_eq!(undo(&h, &pool, &op).await.status, StatusCode::NO_CONTENT);
    let back = h.send(&pool, "GET", &acct_path, None).await;
    assert_eq!(back.body["numbers"][0]["id"], number.as_str());

    // One of its numbers.
    let r = call(&pool, "DELETE", format!("{acct_path}/numbers/{number}"))
        .token(&h.t)
        .if_match(&back.etag())
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let op = history(&h, &pool, "").await[0]["id"].clone();
    assert_eq!(undo(&h, &pool, &op).await.status, StatusCode::NO_CONTENT);
    let back = h.send(&pool, "GET", &acct_path, None).await;
    assert_eq!(back.body["numbers"][0]["id"], number.as_str());

    // Something took its place: refused, and nothing changes.
    delete(&h, &pool, &food_path).await;
    let op = history(&h, &pool, "").await[0]["id"].clone();
    common::household::create(&pool, &h.t, "/api/v1/categories", json!({ "name": "Food" })).await;
    let r = undo(&h, &pool, &op).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(
        h.send(&pool, "GET", &food_path, None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_closed_month_stays_closed(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, _) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    delete(&h, &pool, &format!("/api/v1/transactions/{id}")).await;
    let op = history(&h, &pool, "").await[0]["id"].clone();
    h.put_params(
        &pool,
        "2026-03",
        json!({ "stipends": [{ "party_id": h.alex, "amount": "0" }],
                "funders": [{ "business_id": h.studio, "funder_id": h.household }] }),
    )
    .await;
    assert_eq!(
        h.post_month(&pool, "2026-03", "close").await.status,
        StatusCode::OK
    );
    let r = undo(&h, &pool, &op).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(
        h.post_month(&pool, "2026-03", "reopen").await.status,
        StatusCode::OK
    );
    assert_eq!(undo(&h, &pool, &op).await.status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn what_is_older_than_the_window_is_erased(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, _) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    delete(&h, &pool, &format!("/api/v1/transactions/{id}")).await;
    let op = history(&h, &pool, "").await[0]["id"].clone();
    // As if it was 91 days ago.
    sqlx::query("UPDATE audit_log SET at = at - interval '91 days'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE deleted_row SET at = at - interval '91 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(history(&h, &pool, "").await.is_empty());
    assert_eq!(undo(&h, &pool, &op).await.status, StatusCode::NOT_FOUND);

    let mut db = pool.acquire().await.unwrap();
    store::undo::expire(
        &mut db,
        time::OffsetDateTime::now_utc() - time::Duration::days(90),
    )
    .await
    .unwrap();
    let (rows, copies): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM deleted_row),
                (SELECT count(*) FROM audit_log WHERE before IS NOT NULL OR after IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((rows, copies), (0, 0));
    // Who did what stays.
    let (entries,): (i64,) = sqlx::query_as("SELECT count(*) FROM audit_log")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(entries > 0);
}

/// A script acts for the user who made its token, by the token's name.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_change_names_what_acted_for_the_user(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, _) = groceries(&h, &pool, "2026-03-14", "80.00").await;
    let (_, script) = common::script_token(&pool, "backup").await;
    let path = format!("/api/v1/transactions/{id}");
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = call(&pool, "DELETE", &path)
        .token(&script)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let op = history(&h, &pool, "").await.remove(0);
    assert_eq!((&op["by"], &op["via"]), (&json!(TESTER), &json!("backup")));
    undo(&h, &pool, &op["id"]).await;
    let ops = history(&h, &pool, "").await;
    assert_eq!(ops[0]["undone"]["by"], TESTER);
    assert_eq!(ops[0]["undone"]["via"], Value::Null);
}
