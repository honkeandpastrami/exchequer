//! Opening balances and reconciliations read as one account and a signed
//! amount everywhere: no from, no to, no counterparty. (That no response
//! names what they're stored against is checked on every call, in `common`.)
//! Needs `just db-up`.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::{AssertSqlSafe, SqlSafeStr};

use crate::common::call;
use crate::common::household::H;

async fn get(h: &H, pool: &PgPool, path: &str) -> Value {
    let r = h.send(pool, "GET", &format!("/api/v1{path}"), None).await;
    assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.body);
    r.body
}

fn adjustment(h: &H, kind: &str, account: &str, amount: &str) -> Value {
    json!({ "type": kind, "account_id": account, "commodity_id": h.usd, "amount": amount })
}

/// An opening balance of 100.00 on Alex's checking account, and a
/// reconciliation taking 20.00 from it; returns the reconciled check.
pub async fn set_up(h: &H, pool: &PgPool) -> Value {
    let a = h.alex_checking.as_str();
    let path = format!("/api/v1/accounts/{a}");
    let etag = h.send(pool, "GET", &path, None).await.etag();
    let r = call(pool, "PATCH", &path)
        .token(&h.t)
        .if_match(&etag)
        .json(json!({ "opening_balances": [
            { "commodity_id": h.usd, "date": "2026-01-01", "amount": "100.00" }] }))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let body = json!({ "account_id": a, "date": "2026-01-31", "amount": "80.00" });
    let r = h
        .send(pool, "POST", "/api/v1/balance-checks", Some(body))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let path = format!("/api/v1/balance-checks/{}/reconcile", r.id());
    let body = json!({ "difference": "20.00" });
    let r = h.send(pool, "POST", &path, Some(body)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn lists_and_reports_show_one_account(pool: PgPool) {
    let h = H::new(&pool).await;
    set_up(&h, &pool).await;
    let a = h.alex_checking.as_str();

    let list = get(&h, &pool, "/transactions?kind=adjustment").await;
    let shown: Vec<_> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["splits"].clone(), t["adjustment"].clone()))
        .collect();
    assert_eq!(
        shown,
        [
            (json!([]), adjustment(&h, "reconciliation", a, "-20.00")),
            (json!([]), adjustment(&h, "opening_balance", a, "100.00")),
        ]
    );
    assert_eq!(list["totals"][0]["amount"], "80.00");

    // No counterparty, as a transfer has none.
    let none = get(&h, &pool, "/transactions?counterparty_id=none").await;
    assert_eq!(none["items"].as_array().unwrap().len(), 2);
    let r = h
        .send(
            &pool,
            "POST",
            "/api/v1/query",
            Some(json!({ "group_by": ["counterparty", "kind"] })),
        )
        .await;
    assert_eq!(
        r.body["rows"],
        json!([{ "commodity_id": h.usd, "counterparty_id": null, "kind": "adjustment",
                 "amount": "80.00" }])
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn history_shows_one_account_whenever_it_was_recorded(pool: PgPool) {
    let h = H::new(&pool).await;
    let check = set_up(&h, &pool).await;
    let path = format!("/api/v1/balance-checks/{}", check["id"].as_str().unwrap());
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = call(&pool, "DELETE", &path)
        .token(&h.t)
        .if_match(&etag)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);

    let recorded = async || {
        let ops = get(&h, &pool, "/history").await;
        let op = ops["items"][0].clone();
        let changes = op["changes"].as_array().unwrap();
        let t = changes.iter().find(|c| c["entity"] == "transaction");
        (t.unwrap()["before"].clone(), op)
    };
    let (new, _) = recorded().await;
    assert_eq!(new["splits"], json!([]));
    assert_eq!(
        new["adjustment"],
        adjustment(&h, "reconciliation", &h.alex_checking, "-20.00")
    );

    // As it was recorded up to 4.0.0: a split against a counterparty.
    sqlx::query(
        "UPDATE audit_log SET before = before - 'adjustment' || jsonb_build_object('splits',
             jsonb_build_array(jsonb_build_object('kind', 'adjustment',
                 'from', jsonb_build_object('account_id', $1::text, 'commodity_id', $2::text,
                                            'quantity', '20.00'),
                 'to', jsonb_build_object('counterparty_id', c.id, 'commodity_id', $2::text,
                                          'quantity', '20.00'))))
         FROM counterparty c
         WHERE c.system = 'reconciliation' AND entity = 'transaction' AND action = 'delete'",
    )
    .bind(&h.alex_checking)
    .bind(&h.usd)
    .execute(&pool)
    .await
    .unwrap();
    let (old, op) = recorded().await;
    assert_eq!(old, new);
    let r = h
        .send(
            &pool,
            "POST",
            &format!("/api/v1/history/{}/undo", op["id"]),
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn upgrades_show_one_account(pool: PgPool) {
    let h = H::new(&pool).await;
    set_up(&h, &pool).await;
    // Relabels the opening balance, then deletes both splits.
    let sql = "SELECT migration_changes('split', '{from_counterparty_id}', deletes => true);
               SELECT migration_expects('balances', 'test');
               SELECT migration_expects('balance_checks', 'test');
               UPDATE split SET from_counterparty_id =
                   (SELECT id FROM counterparty WHERE system = 'reconciliation')
               WHERE from_counterparty_id IS NOT NULL;
               DELETE FROM split";
    let m = Migration::new(
        store::schema_version() + 1,
        "test".into(),
        MigrationType::Simple,
        AssertSqlSafe(sql).into_sql_str(),
        false,
    );
    let all = store::MIGRATOR.iter().cloned().chain([m]).collect();
    store::upgrade::run(&pool, &Migrator::with_migrations(all), "9.0.0", None)
        .await
        .unwrap();
    let upgrades = get(&h, &pool, "/upgrades").await;
    let rows = get(&h, &pool, &format!("/upgrades/{}/rows", upgrades[0]["id"])).await;
    let rows = rows["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0]["before"],
        json!({ "adjustment": "opening_balance" })
    );
    assert_eq!(rows[0]["after"], json!({ "adjustment": "reconciliation" }));
    let mut amounts: Vec<&str> = rows[1..]
        .iter()
        .map(|r| {
            let row = r["before"].as_object().unwrap();
            assert_eq!(row["account_id"], h.alex_checking.as_str());
            assert!(
                !row.keys()
                    .any(|k| k.starts_with("from_") || k.starts_with("to_"))
            );
            row["amount"].as_str().unwrap()
        })
        .collect();
    amounts.sort_unstable();
    assert_eq!(amounts, ["-20.00", "100.00"]);
}
