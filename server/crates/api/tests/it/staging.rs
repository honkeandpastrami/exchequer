//! `/api/v1/staging`: changes to anything, with or without a bank file:
//! tried when staged, committed whole, undone whole. Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::household::H;
use common::{Response, call};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

pub struct Set<'a> {
    pub pool: &'a PgPool,
    pub h: &'a H,
    pub path: String,
}

impl<'a> Set<'a> {
    pub async fn new(pool: &'a PgPool, h: &'a H) -> Self {
        let r = h
            .send(
                pool,
                "POST",
                "/api/v1/staging",
                Some(json!({ "title": "Tidy up" })),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        let path = format!("/api/v1/staging/{}", r.id());
        Self { pool, h, path }
    }

    pub async fn file(pool: &'a PgPool, h: &'a H, account: &str, rows: &str) -> Self {
        let query = format!("file_name=a.csv&account_id={account}");
        let r = call(pool, "POST", format!("/api/v1/staging/files?{query}"))
            .token(&h.t)
            .bytes(format!("Date,Description,Amount\n{rows}"))
            .send()
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        let path = format!("/api/v1/staging/{}", r.id());
        Self { pool, h, path }
    }

    pub async fn get(&self) -> Response {
        self.h.send(self.pool, "GET", &self.path, None).await
    }

    pub async fn changes(&self) -> Vec<Value> {
        let r = self
            .h
            .send(self.pool, "GET", &format!("{}/changes", self.path), None)
            .await;
        r.body.as_array().unwrap().clone()
    }

    pub async fn send(&self, method: &str, path: &str, body: Value) -> Response {
        let etag = self.get().await.etag();
        call(self.pool, method, format!("{}{path}", self.path))
            .token(&self.h.t)
            .if_match(&etag)
            .json(body)
            .send()
            .await
    }

    pub async fn edit(&self, changes: Value) -> Value {
        let r = self.send("PATCH", "", json!({ "changes": changes })).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.body
    }

    pub async fn refused(&self, changes: Value) -> String {
        let r = self.send("PATCH", "", json!({ "changes": changes })).await;
        assert!(r.status.is_client_error(), "{} {}", r.status, r.body);
        r.body["detail"].as_str().unwrap().to_owned()
    }

    pub async fn commit(&self) -> Response {
        self.send("POST", "/commit", json!({})).await
    }
}

pub fn id() -> String {
    Uuid::now_v7().to_string()
}

pub fn create(entity: &str, id: &str, set: &Value) -> Value {
    json!({ "entity": entity, "id": id, "action": "create", "set": set })
}

pub fn update(entity: &str, id: &str, set: &Value) -> Value {
    json!({ "entity": entity, "id": id, "action": "update", "set": set })
}

pub fn delete(entity: &str, id: &str) -> Value {
    json!({ "entity": entity, "id": id, "action": "delete" })
}

/// $80 at the store on Alex's card.
async fn groceries(h: &H, pool: &PgPool) -> String {
    let extra = json!({ "purpose_id": h.alex, "category_id": h.shopping });
    let (from, to) = (h.acct(&h.alex_credit), ("counterparty_id", &*h.store));
    let r = h.tx(pool, "2026-03-14", from, to, "80.00", extra).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    r.id()
}

/// Everything the API lists that a set can change.
async fn books(h: &H, pool: &PgPool) -> Value {
    let mut out = json!({});
    for path in [
        "parties",
        "commodities",
        "accounts",
        "categories",
        "counterparties",
        "transactions",
        "balance-checks",
        "prices",
        "settlements/2026-03",
    ] {
        out[path] = h
            .send(pool, "GET", &format!("/api/v1/{path}"), None)
            .await
            .body;
    }
    out
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_mixed_set_is_committed_and_undone_whole(pool: PgPool) {
    let h = H::new(&pool).await;
    let t = groceries(&h, &pool).await;
    let gone = groceries(&h, &pool).await;
    let old =
        common::household::create(&pool, &h.t, "/api/v1/categories", json!({ "name": "Old" }))
            .await;
    // A row of the file is already recorded: only that is noted.
    let extra = json!({ "purpose_id": h.alex, "category_id": h.shopping });
    let (from, to) = (h.acct(&h.alex_checking), ("counterparty_id", &*h.store));
    let r = h.tx(&pool, "2026-03-04", from, to, "9.00", extra).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let before = books(&h, &pool).await;

    let rows = "2026-03-01,VET,-12.00\n2026-03-04,x,-9.00\n";
    let set = Set::file(&pool, &h, &h.alex_checking, rows).await;
    let (sam, wallet, pets, vet, bought, check) = (id(), id(), id(), id(), id(), id());
    let leg = |account: Option<&str>, party: Option<&str>| {
        json!({ "account_id": account, "counterparty_id": party, "commodity_id": h.usd,
                "quantity": "5.00" })
    };
    let changes = json!([
        create("party", &sam, &json!({ "name": "Sam", "kind": "person" })),
        create(
            "account",
            &wallet,
            &json!({ "name": "Wallet", "kind": "checking",
            "owner_id": sam, "opening_balances": [
                { "commodity_id": h.usd, "date": "2026-01-01", "amount": "20.00" }] })
        ),
        create("category", &pets, &json!({ "name": "Pets" })),
        create("counterparty", &vet, &json!({ "name": "Vet" })),
        update("category", &h.shopping, &json!({ "name": "Shops" })),
        delete("category", &old),
        update(
            "transaction",
            &t,
            &json!({ "description": "Cat food", "tags": ["cat"] })
        ),
        delete("transaction", &gone),
        create(
            "transaction",
            &bought,
            &json!({ "date": "2026-03-20",
            "description": "Treats", "splits": [{ "from": leg(Some(&wallet), None),
            "to": leg(None, Some(&vet)), "category_id": pets, "purpose_id": sam }] })
        ),
        update(
            "account",
            &h.alex_credit,
            &json!({ "name": "Alex Card", "opening_balances": [
            { "commodity_id": h.usd, "date": "2026-01-01", "amount": "30.00" }] })
        ),
        create(
            "balance_check",
            &check,
            &json!({ "account_id": wallet, "date": "2026-03-31",
            "amount": "14.00", "reconcile": true })
        ),
        update(
            "settlement",
            "00000000-0000-0000-0000-000000202603",
            &json!({ "stipends": [{ "party_id": h.alex, "amount": "100.00" }] })
        ),
    ]);
    let r = set.edit(changes).await;
    // It's this person's own: nothing to confirm. The file's row isn't done.
    assert_eq!(r["readiness"]["changes"]["ready"], 12, "{r}");
    let row = json!({ "rows": [{ "statement": 0, "position": 0, "set": {
        "counterparty_id": vet, "category_id": pets, "purpose_id": sam } }] });
    let r = set.send("PATCH", "", row).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(books(&h, &pool).await, before, "nothing yet");

    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        (&r.body["added"], &r.body["omitted"], &r.body["changes"]),
        (&json!(1), &json!(1), &json!(12))
    );
    assert_eq!(set.get().await.status, StatusCode::NOT_FOUND);
    let after = books(&h, &pool).await;
    let names = |v: &Value| v["items"].to_string();
    assert!(names(&after["categories"]).contains("Pets"));
    assert!(names(&after["categories"]).contains("Shops"));
    assert!(!names(&after["categories"]).contains("Old"));
    let one = |id: &str| {
        let all = after["transactions"]["items"].as_array().unwrap();
        all.iter().find(|t| t["id"] == id).cloned()
    };
    assert_eq!(one(&t).unwrap()["description"], "Cat food");
    assert_eq!(one(&gone), None);
    assert_eq!(one(&bought).unwrap()["splits"][0]["category_id"], pets);
    let checked = &after["balance-checks"]["items"][0];
    assert_eq!(checked["status"], "matches", "{checked}");

    // One entry in History, which undoes all of it, the file included.
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body;
    let op = &ops["items"][0];
    assert_eq!(op["undoable"], true, "{op}");
    let entities: Vec<&str> = op["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["entity"].as_str().unwrap())
        .collect();
    assert!(entities.contains(&"staged_import"));
    let adds = op["changes"].as_array().unwrap();
    assert!(!adds.iter().any(|c| c["after"]["description"] == "VET"));
    let undo = format!("/api/v1/history/{}/undo", op["id"]);
    let r = h.send(&pool, "POST", &undo, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let mut now = books(&h, &pool).await;
    let sorted = |v: &mut Value| {
        for list in v.as_object_mut().unwrap().values_mut() {
            if let Some(items) = list["items"].as_array_mut() {
                items.sort_by_key(|i| i["id"].to_string());
            }
        }
    };
    let mut before = before;
    sorted(&mut before);
    sorted(&mut now);
    assert_eq!(now, before);
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body;
    assert_eq!(ops["items"][0]["undoes"], op["id"]);
    assert_eq!(ops["items"][0]["undoable"], false, "{ops}");
    let changes = ops["items"][0]["changes"].as_array().unwrap();
    let gone = |c: &Value| c["entity"] == "transaction" && c["action"] == "delete";
    assert!(!changes.iter().any(gone));
    // The file is as if never seen.
    let again = Set::file(&pool, &h, &h.alex_checking, rows).await;
    let rows = h
        .send(&pool, "GET", &format!("{}/rows", again.path), None)
        .await;
    assert_eq!(rows.body["items"][0]["status"], "new");
    assert_eq!(rows.body["items"][1]["status"], "possible_duplicate");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn undo_never_loses_a_later_change(pool: PgPool) {
    let h = H::new(&pool).await;
    let set = Set::new(&pool, &h).await;
    let pets = id();
    set.edit(json!([create(
        "category",
        &pets,
        &json!({ "name": "Pets" })
    )]))
    .await;
    assert_eq!(set.commit().await.status, StatusCode::OK);
    let path = format!("/api/v1/categories/{pets}");
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = call(&pool, "PATCH", &path).token(&h.t).if_match(&etag);
    let r = r.json(json!({ "name": "Animals" })).send().await;
    assert_eq!(r.status, StatusCode::OK);
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body;
    let undo = format!("/api/v1/history/{}/undo", ops["items"][0]["id"]);
    let r = h.send(&pool, "POST", &undo, None).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(
        r.body["detail"],
        "\"Pets\" changed since: undo the later change first"
    );
}

/// A set committed while months had funders can still be undone.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_month_with_funders_is_undone(pool: PgPool) {
    let h = H::new(&pool).await;
    let set = Set::new(&pool, &h).await;
    let stipends = json!({ "stipends": [{ "party_id": h.alex, "amount": "100.00" }] });
    let month = "00000000-0000-0000-0000-000000202603";
    set.edit(json!([update("settlement", month, &stipends)]))
        .await;
    assert_eq!(set.commit().await.status, StatusCode::OK);
    sqlx::query("UPDATE audit_log SET after = after || $1 WHERE entity = 'settlement'")
        .bind(json!({ "funders": [{ "business_id": h.studio, "funder_id": h.alex }] }))
        .execute(&pool)
        .await
        .unwrap();
    let ops = h.send(&pool, "GET", "/api/v1/history", None).await.body;
    let undo = format!("/api/v1/history/{}/undo", ops["items"][0]["id"]);
    let r = h.send(&pool, "POST", &undo, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let path = "/api/v1/settlements/2026-03";
    let now = h.send(&pool, "GET", path, None).await.body;
    assert_eq!(now["stipends"], json!([]));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn what_changed_since_is_seen_before_committing(pool: PgPool) {
    let h = H::new(&pool).await;
    let t = groceries(&h, &pool).await;
    let set = Set::new(&pool, &h).await;
    set.edit(json!([update(
        "transaction",
        &t,
        &json!({ "tags": ["cat"] })
    )]))
    .await;
    // Edited in the books meanwhile.
    let path = format!("/api/v1/transactions/{t}");
    let was = h.send(&pool, "GET", &path, None).await;
    let mut body = json!({ "date": was.body["date"], "description": "Mine",
                           "splits": was.body["splits"] });
    body["splits"][0].as_object_mut().unwrap().remove("kind");
    let r = call(&pool, "PUT", &path).token(&h.t).if_match(&was.etag());
    let r = r.json(body).send().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let c = &set.changes().await[0];
    assert_eq!(c["state"], "incomplete");
    assert_eq!(c["problem"], "it changed in the books since");
    assert_eq!(set.get().await.body["readiness"]["state"], "incomplete");
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::CONFLICT);

    // Edited again, it's a change to what's there now, which stays.
    set.edit(json!([update("transaction", &t, &json!({}))]))
        .await;
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let now = h.send(&pool, "GET", &path, None).await.body;
    assert_eq!(
        (&now["description"], &now["tags"]),
        (&json!("Mine"), &json!(["cat"]))
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_omitted_change_is_left_out(pool: PgPool) {
    let h = H::new(&pool).await;
    let set = Set::file(&pool, &h, &h.alex_checking, "2026-03-01,VET,-12.00\n").await;
    let (pets, vet) = (id(), id());
    let r = set
        .send(
            "PATCH",
            "",
            json!({ "changes": [create("category", &pets, &json!({ "name": "Pets" })),
                                create("counterparty", &vet, &json!({ "name": "Vet" }))],
                    "rows": [{ "statement": 0, "position": 0, "set": {
                        "counterparty_id": vet, "category_id": pets, "purpose_id": h.alex } }] }),
        )
        .await;
    assert_eq!(r.body["readiness"]["state"], "ready", "{}", r.body);
    let omit = |on: bool| json!([{ "entity": "category", "id": pets, "omitted": on }]);
    // The row needs another category now, and has its own back after.
    let r = set.edit(omit(true)).await;
    assert_eq!(r["readiness"]["rows"]["incomplete"], 1, "{r}");
    assert_eq!(r["readiness"]["changes"]["omitted"], 1);
    assert_eq!(set.commit().await.status, StatusCode::CONFLICT);
    let r = set.edit(omit(false)).await;
    assert_eq!(r["readiness"]["state"], "ready", "{r}");
    // Discarded, nothing refers to it any more.
    let discard = json!([{ "entity": "category", "id": pets, "action": "discard" }]);
    let r = set.edit(discard).await;
    assert_eq!(r["readiness"]["rows"]["incomplete"], 1, "{r}");
    let row = json!({ "rows": [{ "statement": 0, "position": 0, "set": {
        "category_id": h.shopping } }] });
    set.send("PATCH", "", row).await;
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

/// The file is for an account the set creates, whose opening balance looks
/// like one of its rows.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_file_for_a_new_account(pool: PgPool) {
    let h = H::new(&pool).await;
    let file = crate::imports::ofx(crate::imports::CARD);
    let r = call(&pool, "POST", "/api/v1/staging/files")
        .token(&h.t)
        .bytes(file)
        .send()
        .await;
    let set = Set {
        pool: &pool,
        h: &h,
        path: format!("/api/v1/staging/{}", r.id()),
    };
    let rows = h
        .send(&pool, "GET", &format!("{}/rows", set.path), None)
        .await
        .body;
    let first = &rows["items"][0];
    let amount = first["amount"].as_str().unwrap().trim_start_matches('-');
    let card = id();
    let label = json!({ "counterparty_id": h.store, "category_id": h.shopping,
                        "purpose_id": h.alex });
    let every: Vec<Value> = rows["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!({ "statement": 0, "position": r["position"], "set": label }))
        .collect();
    let r = set
        .send(
            "PATCH",
            "",
            json!({
                "changes": [create("account", &card, &json!({ "name": "New card",
                    "kind": "credit_card", "owner_id": h.alex, "opening_balances": [
                        { "commodity_id": h.usd, "date": first["date"], "amount": amount }] }))],
                "statements": [{ "position": 0, "set": { "account_id": card } }],
                "rows": every,
            }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let account = h
        .send(&pool, "GET", &format!("/api/v1/accounts/{card}"), None)
        .await;
    assert_eq!(account.body["numbers"][0]["last4"], "2222");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn what_breaks_a_rule_is_not_staged(pool: PgPool) {
    let h = H::new(&pool).await;
    let set = Set::new(&pool, &h).await;
    assert_eq!(set.get().await.body["readiness"]["state"], "incomplete");
    let r = set.commit().await;
    assert_eq!(r.body["detail"], "there's nothing to commit");
    let why = set
        .refused(json!([create(
            "category",
            &id(),
            &json!({ "name": "Shopping" })
        )]))
        .await;
    assert_eq!(
        why,
        "category \"Shopping\": a category named \"Shopping\" already exists"
    );
    let why = set
        .refused(json!([create("category", &id(), &json!({ "nom": "X" }))]))
        .await;
    assert!(why.contains("unknown field `nom`"), "{why}");
    let why = set.refused(json!([delete("tag", &id())])).await;
    assert_eq!(why, "no such tag");
    // Back as it was: nothing's staged.
    set.edit(json!([update(
        "category",
        &h.shopping,
        &json!({ "name": "Shops" })
    )]))
    .await;
    assert_eq!(set.changes().await.len(), 1);
    set.edit(json!([update(
        "category",
        &h.shopping,
        &json!({ "name": "Shopping" })
    )]))
    .await;
    assert_eq!(set.changes().await.len(), 0);
}

/// Trying a change again, on another day, isn't a change to it.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_price_stays_as_seen(pool: PgPool) {
    let h = H::new(&pool).await;
    let price = |rate: &str| {
        let eur = Uuid::from_u128(7).to_string();
        json!({ "base_id": eur, "quote_id": h.usd, "date": "2026-03-02", "rate": rate })
    };
    let (eur, p) = (Uuid::from_u128(7).to_string(), id());
    let set = Set::new(&pool, &h).await;
    let new = json!({ "code": "EUR", "kind": "fiat", "precision": 2 });
    set.edit(json!([
        create("commodity", &eur, &new),
        create("price", &p, &price("1.10"))
    ]))
    .await;
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    let set = Set::new(&pool, &h).await;
    set.edit(json!([update("price", &p, &json!({ "rate": "1.20" }))]))
        .await;
    let r = set.commit().await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = h.send(&pool, "GET", "/api/v1/prices?limit=1", None).await;
    assert_eq!(r.body["items"][0]["rate"], "1.2", "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_commit_waits_for_an_edit_of_another_set(pool: PgPool) {
    let h = H::new(&pool).await;
    let line = "03/01/2026,CORNER CAFE,-4.50\n";
    let first = Set::file(&pool, &h, &h.alex_credit, line).await;
    let second = Set::file(&pool, &h, &h.alex_credit, line).await;
    let r = first
        .send(
            "PATCH",
            "/rows/0/0",
            json!({ "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.alex }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);

    // The second's being edited while the first's committed, which makes the
    // second's row a duplicate: both get to it.
    let mut edit = pool.begin().await.unwrap();
    let id: Uuid = second.path.rsplit('/').next().unwrap().parse().unwrap();
    store::imports::lock(&mut *edit, id).await.unwrap();
    let editing = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        sqlx::query("UPDATE staged_row SET set_description = 'Coffee' WHERE import_id = $1")
            .bind(id)
            .execute(&mut *edit)
            .await
            .unwrap();
        edit.rollback().await.unwrap();
    };
    let (r, ()) = tokio::join!(first.commit(), editing);
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let path = format!("{}/rows", second.path);
    let r = h.send(&pool, "GET", &path, None).await;
    assert_eq!(r.body["items"][0]["status"], "duplicate", "{}", r.body);
}
