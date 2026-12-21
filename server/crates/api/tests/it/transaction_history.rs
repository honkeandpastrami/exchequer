//! A transaction's history and restoring an earlier version: undoing an
//! edit, bringing back a deleted transaction (with its bank rows, into its
//! batch or a new one if that was undone), and what a restore refuses.
//! Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::household::H;
use common::{Response, TESTER, call};
use serde_json::{Value, json};
use sqlx::PgPool;

/// A grocery run on Alex's card: `(id, etag)`.
async fn groceries(h: &H, pool: &PgPool, qty: &str) -> (String, String) {
    let r = h
        .tx(
            pool,
            "2026-03-14",
            h.acct(&h.alex_credit),
            ("counterparty_id", &h.store),
            qty,
            json!({ "purpose_id": h.alex, "category_id": h.shopping }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    (r.id(), r.etag())
}

async fn history(h: &H, pool: &PgPool, id: &str) -> Vec<Value> {
    let r = h
        .send(
            pool,
            "GET",
            &format!("/api/v1/transactions/{id}/history"),
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body.as_array().unwrap().clone()
}

async fn restore(h: &H, pool: &PgPool, id: &str, change: &str, etag: Option<&str>) -> Response {
    let mut c = call(pool, "POST", format!("/api/v1/transactions/{id}/restore"))
        .token(&h.t)
        .json(json!({ "change_id": change }));
    if let Some(e) = etag {
        c = c.if_match(e);
    }
    c.send().await
}

fn amount(t: &Value) -> &str {
    t["splits"][0]["from"]["quantity"].as_str().unwrap()
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_edit_is_undone(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, v1) = groceries(&h, &pool, "80.00").await;
    let path = format!("/api/v1/transactions/{id}");

    // Overwritten with another transaction's form.
    let mut other = h.send(&pool, "GET", &path, None).await.body;
    other["description"] = json!("Hardware");
    other["date"] = json!("2026-03-20");
    other["splits"][0]["from"]["quantity"] = json!("12.50");
    other["splits"][0]["to"]["quantity"] = json!("12.50");
    for k in ["id", "import_batch_id"] {
        other.as_object_mut().unwrap().remove(k);
    }
    other["splits"][0].as_object_mut().unwrap().remove("kind");
    let r = call(&pool, "PUT", &path)
        .token(&h.t)
        .if_match(&v1)
        .json(other)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v2 = r.etag();

    // Newest first, each with who and the transaction before and after.
    let changes = history(&h, &pool, &id).await;
    assert_eq!(changes.len(), 2);
    let (edit, create) = (&changes[0], &changes[1]);
    assert_eq!(
        (edit["action"].as_str(), create["action"].as_str()),
        (Some("update"), Some("create"))
    );
    assert_eq!(edit["by"], TESTER);
    assert_eq!(edit["before"]["description"], "x");
    assert_eq!(amount(&edit["before"]), "80.00");
    assert_eq!(edit["after"]["description"], "Hardware");
    assert_eq!(edit["after"]["splits"][0]["kind"], "expense");
    assert!(create.get("before").is_none());
    let edit_id = edit["id"].as_str().unwrap();

    // Like an edit: If-Match is required, and must be current.
    let r = restore(&h, &pool, &id, edit_id, None).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
    let r = restore(&h, &pool, &id, edit_id, Some(&v1)).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    // Nothing comes before a create, and a change must be this transaction's.
    let r = restore(&h, &pool, &id, create["id"].as_str().unwrap(), Some(&v2)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    let (other_id, _) = groceries(&h, &pool, "5.00").await;
    let other_create = history(&h, &pool, &other_id).await[0]["id"].clone();
    let r = restore(&h, &pool, &id, other_create.as_str().unwrap(), Some(&v2)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);

    let r = restore(&h, &pool, &id, edit_id, Some(&v2)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (
            r.body["date"].as_str(),
            r.body["description"].as_str(),
            amount(&r.body)
        ),
        (Some("2026-03-14"), Some("x"), "80.00")
    );
    assert_ne!(r.etag(), v2);
    let got = h.send(&pool, "GET", &path, None).await;
    assert_eq!(got.body, r.body);

    // The restore is a change too, so it can be undone in turn.
    let changes = history(&h, &pool, &id).await;
    assert_eq!(changes.len(), 3);
    assert_eq!(changes[0]["action"], "update");
    assert_eq!(changes[0]["before"]["description"], "Hardware");
    // The other transaction was left alone.
    assert_eq!(history(&h, &pool, &other_id).await.len(), 1);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_delete_is_undone_with_its_bank_rows(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, etag) = groceries(&h, &pool, "80.00").await;
    let path = format!("/api/v1/transactions/{id}");
    let batch = h.send(&pool, "GET", &path, None).await.body["import_batch_id"].clone();
    // As if imported: a bank row's fingerprint points at it.
    sqlx::query(
        "INSERT INTO import_fingerprint (account_id, fingerprint, transaction_id)
         VALUES ($1::uuid, 'row-1', $2::uuid)",
    )
    .bind(&h.alex_credit)
    .bind(&id)
    .execute(&pool)
    .await
    .unwrap();

    let r = call(&pool, "DELETE", &path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        h.send(&pool, "GET", &path, None).await.status,
        StatusCode::NOT_FOUND
    );

    // It's listed as deleted, as it was, and its history is still there.
    let r = h
        .send(&pool, "GET", "/api/v1/deleted-transactions", None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let items = r.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], id.as_str());
    assert_eq!(items[0]["by"], TESTER);
    assert_eq!(amount(&items[0]["transaction"]), "80.00");
    let changes = history(&h, &pool, &id).await;
    assert_eq!(changes[0]["action"], "delete");
    assert_eq!(changes[0]["id"], items[0]["change_id"]);

    // No If-Match: there's nothing to have read.
    let r = restore(
        &h,
        &pool,
        &id,
        items[0]["change_id"].as_str().unwrap(),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(r.body["id"], id.as_str());
    assert_eq!(r.body["import_batch_id"], batch);
    assert_eq!(amount(&r.body), "80.00");
    assert_eq!(
        h.send(&pool, "GET", &path, None).await.status,
        StatusCode::OK
    );
    let rows = h
        .send(&pool, "GET", &format!("{path}/imported-rows"), None)
        .await;
    assert_eq!(rows.body[0]["fingerprint"], "row-1", "{}", rows.body);

    let r = h
        .send(&pool, "GET", "/api/v1/deleted-transactions", None)
        .await;
    assert_eq!(r.body["items"], json!([]));
    let changes = history(&h, &pool, &id).await;
    assert_eq!(changes.len(), 3);
    assert_eq!(changes[0]["action"], "create");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_transaction_from_an_undone_batch_gets_a_batch_of_its_own(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, _) = groceries(&h, &pool, "80.00").await;
    let path = format!("/api/v1/transactions/{id}");
    let batch = h.send(&pool, "GET", &path, None).await.body["import_batch_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let batch_path = format!("/api/v1/import-batches/{batch}");
    let etag = h.send(&pool, "GET", &batch_path, None).await.etag();
    let r = call(&pool, "DELETE", &batch_path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);

    let change = history(&h, &pool, &id).await[0]["id"].clone();
    let r = restore(&h, &pool, &id, change.as_str().unwrap(), None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_ne!(r.body["import_batch_id"], batch.as_str());
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_restore_keeps_the_rules(pool: PgPool) {
    let h = H::new(&pool).await;
    let (id, etag) = groceries(&h, &pool, "80.00").await;
    let path = format!("/api/v1/transactions/{id}");
    call(&pool, "DELETE", &path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    let change = history(&h, &pool, &id).await[0]["id"].clone();
    let change = change.as_str().unwrap();

    // March is closed now: it can't come back into it.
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
    let r = restore(&h, &pool, &id, change, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(
        h.post_month(&pool, "2026-03", "reopen").await.status,
        StatusCode::OK
    );

    // Unknown transactions have no history.
    let r = h
        .send(
            &pool,
            "GET",
            "/api/v1/transactions/0190a0a0-0000-7000-8000-000000000000/history",
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let r = restore(&h, &pool, &id, change, None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    // Restoring twice: it exists now, so If-Match is needed.
    let r = restore(&h, &pool, &id, change, None).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_REQUIRED);
}
