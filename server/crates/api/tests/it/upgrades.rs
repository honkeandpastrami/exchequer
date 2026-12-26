//! `/api/v1/upgrades`: what migrations changed, and upgrades that failed.
//! Needs `just db-up`.

use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::{AssertSqlSafe, SqlSafeStr};

use crate::common::household::H;

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn lists_upgrades_and_the_rows_they_changed(pool: PgPool) {
    let h = H::new(&pool).await;
    let r = h
        .tx(
            &pool,
            "2026-03-14",
            h.acct(&h.alex_credit),
            ("counterparty_id", &h.store),
            "80.00",
            json!({ "purpose_id": h.alex, "category_id": h.shopping }),
        )
        .await;
    let id = r.id();
    let get = async |path: &str| {
        let r = h.send(&pool, "GET", path, None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.body
    };
    assert_eq!(get("/api/v1/upgrades").await, json!([]));

    let next = store::schema_version() + 1;
    let sql = "SELECT migration_changes('split', '{purpose_id,to_quantity,from_quantity}');
               SELECT migration_changes('tag', adds => true);
               UPDATE split SET purpose_id = (SELECT id FROM party WHERE kind = 'household'),
                   from_quantity = 80.000, to_quantity = 80.000;
               INSERT INTO tag (id, name) VALUES (gen_random_uuid(), 'new')";
    let m = Migration::new(
        next,
        "move to household".into(),
        MigrationType::Simple,
        AssertSqlSafe(sql).into_sql_str(),
        false,
    );
    let all = store::MIGRATOR.iter().cloned().chain([m]).collect();
    store::upgrade::record_failure(&pool, "2.0.0", None, "disk full")
        .await
        .unwrap();
    store::upgrade::run(
        &pool,
        &Migrator::with_migrations(all),
        "2.0.1",
        Some("x.dump"),
    )
    .await
    .unwrap();

    let list = get("/api/v1/upgrades").await;
    assert_eq!(list[0]["release"], "2.0.1");
    assert_eq!(list[0]["backup"], "x.dump");
    assert_eq!(list[0]["has_rows"], true);
    assert_eq!(
        list[0]["migrations"],
        json!([{ "version": next, "description": "move to household", "rows": [
            { "table": "split", "action": "change", "count": 1 },
            { "table": "tag", "action": "add", "count": 1 }] }])
    );
    assert_eq!(list[1]["failed"], true);
    assert_eq!(list[1]["error"], "disk full");

    let path = format!("/api/v1/upgrades/{}/rows?limit=1", list[0]["id"]);
    let page = get(&path).await;
    let row = &page["items"][0];
    assert_eq!(
        row["before"],
        json!({ "purpose_id": h.alex, "from_quantity": "80.00", "to_quantity": "80.00" })
    );
    assert_eq!(
        row["after"],
        json!({ "purpose_id": h.household, "from_quantity": "80.000", "to_quantity": "80.000" })
    );
    assert_eq!(row["transaction"]["id"], id);
    assert_eq!(row["transaction"]["date"], "2026-03-14");
    let cursor = page["next_cursor"].as_str().unwrap();
    let page = get(&format!("{path}&cursor={cursor}")).await;
    assert_eq!(page["items"][0]["after"]["name"], "new");
    assert_eq!(page["next_cursor"], serde_json::Value::Null);
}
