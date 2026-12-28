//! `/api/v1/backups`, and when the server asks for backups, against a
//! stand-in backup manager. Needs `just db-up`.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::common::household::H;
use crate::common::{call, new_token};

/// What a passkey gives the browser.
const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// What the stand-in says of its backups, and what it was asked for.
#[derive(Clone)]
struct Manager {
    status: Arc<Mutex<Value>>,
    asked: Arc<Mutex<Vec<String>>>,
    /// How long a backup takes, in milliseconds.
    takes: Arc<AtomicU64>,
    backups: api::Backups,
}

impl Manager {
    /// With its newest backup `newest` ago (or none), and a server that waits
    /// this many milliseconds after an event or a change.
    async fn new(newest: Option<time::Duration>, event: u64, change: u64) -> Self {
        let waits = api::Waits {
            event: Duration::from_millis(event),
            change: Duration::from_millis(change),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            backup_client::Client::new(&format!("http://{}", listener.local_addr().unwrap()));
        let m = Self {
            status: Arc::new(Mutex::new(status(newest))),
            asked: Arc::default(),
            takes: Arc::default(),
            backups: api::Backups::new(client, waits),
        };
        let (said, heard, takes) = (m.status.clone(), m.asked.clone(), m.takes.clone());
        let app = axum::Router::new()
            .route("/healthz", get(async || Json(true)))
            .route(
                "/status",
                get(move || async move { Json(said.lock().unwrap().clone()) }),
            )
            .route("/copies", post(async || Json(true)))
            .route(
                "/openings/answer",
                post(async |Json(o): Json<Value>| {
                    Json(o == json!({ "code": "c0de", "secret": SECRET }))
                }),
            )
            .route(
                "/backups",
                post(move |Json(r): Json<Value>| async move {
                    let reason = r["reason"].as_str().unwrap().to_owned();
                    heard.lock().unwrap().push(reason.clone());
                    tokio::time::sleep(Duration::from_millis(takes.load(Relaxed))).await;
                    let failed = json!({ "at": ago(time::Duration::ZERO), "reason": reason, "error": "disk full" });
                    (StatusCode::INTERNAL_SERVER_ERROR, Json(failed)).into_response()
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        m
    }

    /// What it's been asked for once it's been asked `n` times.
    async fn asked(&self, n: usize) -> Vec<String> {
        for _ in 0..100 {
            if self.asked.lock().unwrap().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Long enough for one too many to show.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.asked.lock().unwrap().clone()
    }
}

fn ago(d: time::Duration) -> String {
    (OffsetDateTime::now_utc() - d).format(&Rfc3339).unwrap()
}

fn status(newest: Option<time::Duration>) -> Value {
    let newest = newest.map(|d| {
        json!({ "file": "exchequer-x.dump", "at": ago(d), "bytes": 1000, "schema": 33,
                       "location": "local" })
    });
    let all: Vec<&Value> = newest.iter().collect();
    json!({ "backups": all, "local": { "newest": newest, "last_failure": null, "count": 1, "bytes": 1000,
                       "max_age_days": 365, "max_bytes": 5000 } })
}

async fn read(pool: &PgPool, t: &str, b: &api::Backups) -> Value {
    let r = call(pool, "GET", "/api/v1/backups")
        .token(t)
        .backups(b)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

/// Dates every change so far `d` ago.
async fn changed(pool: &PgPool, d: time::Duration) {
    sqlx::query("UPDATE audit_log SET at = $1")
        .bind(OffsetDateTime::now_utc() - d)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn status_says_what_needs_attention(pool: PgPool) {
    let h = H::new(&pool).await;
    let off = read(&pool, &h.t, &api::Backups::default()).await;
    assert_eq!(off["state"], "off");
    let nobody = backup_client::Client::new("http://127.0.0.1:1");
    let r = read(
        &pool,
        &h.t,
        &api::Backups::new(nobody, api::Waits::default()),
    )
    .await;
    assert_eq!(r["state"], "unreachable");
    assert!(r["last_failure"]["error"].is_string());

    // Changes waiting for a backup are fine for 2 days.
    let m = Manager::new(Some(time::Duration::days(5)), 50, 50).await;
    changed(&pool, time::Duration::hours(47)).await;
    let r = read(&pool, &h.t, &m.backups).await;
    assert_eq!(r["state"], "ok", "{r}");
    assert!(r["unsaved_since"].is_string());
    assert_eq!(r["last_backup"]["bytes"], 1000);
    assert_eq!(r["stored"]["max_bytes"], 5000);
    let listed = &r["backups"][0];
    assert_eq!(listed["file"], "exchequer-x.dump");
    assert_eq!(
        (&listed["bytes"], &listed["location"]),
        (&json!(1000), &json!("local"))
    );
    assert_eq!(listed["at"], r["last_backup"]["at"]);
    assert_eq!(r["copies"], Value::Null);
    changed(&pool, time::Duration::hours(49)).await;
    let r = read(&pool, &h.t, &m.backups).await;
    assert_eq!(r["state"], "overdue", "{r}");
    // Never backed up at all.
    *m.status.lock().unwrap() = status(None);
    assert_eq!(read(&pool, &h.t, &m.backups).await["state"], "overdue");
    // Nothing changed since the last backup, however old it is.
    changed(&pool, time::Duration::days(9)).await;
    *m.status.lock().unwrap() = status(Some(time::Duration::days(5)));
    let r = read(&pool, &h.t, &m.backups).await;
    assert_eq!(
        (&r["state"], &r["unsaved_since"]),
        (&json!("ok"), &Value::Null)
    );

    // Nor by a sign-in.
    new_token_entry(&pool).await;
    assert_eq!(read(&pool, &h.t, &m.backups).await, r);

    // A failure is shown, but only one that blocked an upgrade is urgent,
    // and only until a backup works.
    for (reason, at, state) in [
        ("import", time::Duration::hours(1), "ok"),
        ("migration", time::Duration::hours(1), "upgrade_blocked"),
        ("migration", time::Duration::days(6), "ok"),
    ] {
        m.status.lock().unwrap()["local"]["last_failure"] =
            json!({ "at": ago(at), "reason": reason, "error": "disk full" });
        let r = read(&pool, &h.t, &m.backups).await;
        assert_eq!(r["state"], state, "{reason}: {r}");
        assert_eq!(r["last_failure"]["error"], "disk full");
    }

    m.status.lock().unwrap()["local"]["bytes"] = json!(5001);
    assert_eq!(read(&pool, &h.t, &m.backups).await["state"], "over_limit");
    m.status.lock().unwrap()["local"]["old_container"] = json!(true);
    let r = read(&pool, &h.t, &m.backups).await;
    assert_eq!(r["state"], "old_container");
}

/// What a sign-in leaves in the audit log.
async fn new_token_entry(pool: &PgPool) {
    let entry = store::audit::Entry {
        actor: None,
        action: store::audit::Action::Create,
        entity: "token",
        entity_id: uuid::Uuid::now_v7(),
        before: None,
        after: None,
    };
    store::audit::record(pool, entry).await.unwrap();
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn says_whether_copies_to_the_cloud_work(pool: PgPool) {
    let h = H::new(&pool).await;
    let m = Manager::new(Some(time::Duration::ZERO), 50, 50).await;
    let hours = time::Duration::hours;
    let failure = json!({ "at": ago(hours(1)), "error": "Azure refused the link." });
    let key = backup_client::keys::public(SECRET).unwrap();
    sqlx::query(
        "INSERT INTO passkey (id, user_id, credential_id, name, credential, backup_key)
         SELECT gen_random_uuid(), id, 'x', 'Mac', '{}', $1 FROM app_user LIMIT 1",
    )
    .bind(key)
    .execute(&pool)
    .await
    .unwrap();
    for (failure, waiting, keeps_deleted, state) in [
        (Value::Null, None, false, "ok"),
        // Waiting for its turn, or for the host to be awake.
        (Value::Null, Some(hours(60)), false, "ok"),
        (failure.clone(), Some(hours(47)), false, "ok"),
        (failure.clone(), None, false, "ok"),
        (failure, Some(hours(49)), false, "copy_overdue"),
        (Value::Null, None, true, "copies_kept"),
    ] {
        m.status.lock().unwrap()["copies"] = json!({
            "location": "azure:books/exchequer", "count": 1, "bytes": 1200,
            "newest": { "file": "exchequer-x.dump.age", "at": ago(hours(50)), "bytes": 1200,
                        "schema": 33, "location": "azure:books/exchequer" },
            "max_age_days": 365, "max_bytes": 7000, "failure": failure,
            "waiting_since": waiting.map(ago), "keeps_deleted": keeps_deleted,
        });
        let r = read(&pool, &h.t, &m.backups).await;
        assert_eq!(r["state"], state, "{r}");
        let c = &r["copies"];
        assert_eq!(c["location"], "azure:books/exchequer");
        assert_eq!(c["last_copy"]["bytes"], 1200);
        assert_eq!(c["stored"]["max_bytes"], 7000);
        assert_eq!(c["failure"]["error"], failure["error"]);
        assert_eq!(c["waiting_since"].is_string(), waiting.is_some());
    }
    for (left, state) in [
        (hours(24 * 15), "ok"),
        (hours(24 * 13), "copies_link_expiring"),
        (hours(-1), "copies_link_expired"),
    ] {
        m.status.lock().unwrap()["copies"]["keeps_deleted"] = json!(false);
        m.status.lock().unwrap()["copies"]["link_expires"] = json!(ago(-left));
        let r = read(&pool, &h.t, &m.backups).await;
        assert_eq!(r["state"], state, "{r}");
        assert!(r["copies"]["link_expires"].is_string());
    }
    m.status.lock().unwrap()["copies"]["link_expires"] = Value::Null;
    // Without a passkey's key, nobody could open them.
    sqlx::query("UPDATE passkey SET backup_key = NULL")
        .execute(&pool)
        .await
        .unwrap();
    let r = read(&pool, &h.t, &m.backups).await;
    assert_eq!(r["state"], "copies_need_passkey");
    // What's wrong locally comes first.
    m.status.lock().unwrap()["local"]["bytes"] = json!(5001);
    assert_eq!(read(&pool, &h.t, &m.backups).await["state"], "over_limit");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_restore_is_answered_without_a_token(pool: PgPool) {
    let m = Manager::new(None, 50, 50).await;
    let answer = async |code: &str| {
        call(&pool, "POST", "/api/v1/auth/open-backup")
            .json(json!({ "code": code, "backup_secret": SECRET }))
            .backups(&m.backups)
            .send()
            .await
            .status
    };
    assert_eq!(answer("nope").await, StatusCode::NOT_FOUND);
    assert_eq!(answer("c0de").await, StatusCode::NO_CONTENT);
}

/// Adds a party, as any change to the ledger.
async fn change(pool: &PgPool, t: &str, m: &Manager, name: &str) {
    let r = call(pool, "POST", "/api/v1/parties")
        .token(t)
        .backups(&m.backups)
        .json(json!({ "name": name, "kind": "person" }))
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn asked_once_changes_stop(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let m = Manager::new(None, 50, 600).await;
    let run = tokio::spawn(m.backups.clone().run(pool.clone()));
    for name in ["Ana", "Ben", "Cleo"] {
        change(&pool, &t, &m, name).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(m.asked.lock().unwrap().is_empty(), "still changing");
    }
    // The stand-in fails: 3 tries, then nothing until something changes.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(m.asked(3).await, ["changes"; 3]);
    change(&pool, &t, &m, "Dora").await;
    assert_eq!(m.asked(4).await.len(), 4);
    run.abort();
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn asked_after_a_start_only_if_something_changed(pool: PgPool) {
    H::new(&pool).await;
    changed(&pool, time::Duration::days(3)).await;
    for (newest, wanted) in [(5, true), (2, false)] {
        let m = Manager::new(Some(time::Duration::days(newest)), 50, 50).await;
        let run = tokio::spawn(m.backups.clone().run(pool.clone()));
        let asked = m.asked(usize::from(wanted)).await;
        assert_eq!(!asked.is_empty(), wanted, "{newest}");
        run.abort();
    }
}

/// A statement with a balance and no transactions.
const OFX: &str = "OFXHEADER:100\r\nDATA:OFXSGML\r\nVERSION:102\r\nSECURITY:NONE\r\n\
ENCODING:USASCII\r\nCHARSET:1252\r\nCOMPRESSION:NONE\r\nOLDFILEUID:NONE\r\nNEWFILEUID:NONE\r\n\r\n\
<OFX><SIGNONMSGSRSV1><SONRS><STATUS><CODE>0<SEVERITY>INFO</STATUS>\
<DTSERVER>20260331120000<LANGUAGE>ENG</SONRS></SIGNONMSGSRSV1>\
<CREDITCARDMSGSRSV1><CCSTMTTRNRS><TRNUID>1<STATUS><CODE>0<SEVERITY>INFO</STATUS>\
<CCSTMTRS><CURDEF>USD<CCACCTFROM><ACCTID>4111000011112222</CCACCTFROM>\
<BANKTRANLIST><DTSTART>20260301<DTEND>20260331</BANKTRANLIST>\
<LEDGERBAL><BALAMT>0.00<DTASOF>20260331</LEDGERBAL>\
</CCSTMTRS></CCSTMTTRNRS></CREDITCARDMSGSRSV1></OFX>";

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn asked_after_imports_and_closed_settlements(pool: PgPool) {
    let h = H::new(&pool).await;
    let m = Manager::new(Some(time::Duration::ZERO), 50, 60_000).await;
    let run = tokio::spawn(m.backups.clone().run(pool.clone()));
    let send = async |method: &str, path: &str, etag: &str, body: Value| {
        let c = call(&pool, method, path).token(&h.t).backups(&m.backups);
        c.if_match(etag).json(body).send().await
    };

    let r = call(&pool, "POST", "/api/v1/staging/files?file_name=a.ofx")
        .token(&h.t)
        .backups(&m.backups)
        .bytes(OFX)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let path = format!("/api/v1/staging/{}", r.id());
    let account = json!({ "account_id": h.alex_credit });
    let r = send("PATCH", &format!("{path}/statements/0"), &r.etag(), account).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(m.asked(0).await.is_empty(), "nothing is imported yet");
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = send("POST", &format!("{path}/commit"), &etag, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(m.asked(1).await, ["import"]);

    let params = json!({ "stipends": [{ "party_id": h.alex, "amount": "0" }],
                         "funders": [{ "business_id": h.studio, "funder_id": h.household }] });
    h.put_params(&pool, "2026-06", params).await;
    let path = "/api/v1/settlements/2026-06";
    for action in ["close", "reopen"] {
        let etag = h.send(&pool, "GET", path, None).await.etag();
        let r = send("POST", &format!("{path}/{action}"), &etag, json!({})).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        // Closing asks; reopening doesn't.
        assert_eq!(m.asked(2).await, ["import", "settlement"], "{action}");
    }
    run.abort();
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn backs_up_when_asked(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let send = async |method: &str, path: &str, b: &api::Backups| {
        call(&pool, method, path).token(&t).backups(b).send().await
    };

    let nobody = backup_client::Client::new("http://127.0.0.1:1");
    let nobody = api::Backups::new(nobody, api::Waits::default());
    for b in [api::Backups::default(), nobody] {
        let r = send("POST", "/api/v1/backups", &b).await;
        assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE, "{}", r.body);
        assert_eq!(r.body["type"], "urn:exchequer:problem:backups-unavailable");
    }

    let m = Manager::new(Some(time::Duration::ZERO), 60_000, 60_000).await;
    m.takes.store(700, Relaxed);
    change(&pool, &t, &m, "Ana").await;
    // It answers before the backup is done, and a second one joins it.
    for _ in 0..2 {
        let r = send("POST", "/api/v1/backups", &m.backups).await;
        assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
        assert_eq!(r.body["running"], true);
    }
    assert_eq!(read(&pool, &t, &m.backups).await["running"], true);
    let r = send("GET", "/api/v1/backups?wait=20", &m.backups).await;
    assert_eq!(r.body["running"], false, "{}", r.body);
    assert_eq!(m.asked(1).await, ["manual"]);

    // The next one is its own.
    send("POST", "/api/v1/backups", &m.backups).await;
    assert_eq!(m.asked(2).await, ["manual"; 2]);
    send("GET", "/api/v1/backups?wait=20", &m.backups).await;

    // None is made if the last one is up to date.
    changed(&pool, time::Duration::hours(1)).await;
    new_token_entry(&pool).await;
    let r = send("POST", "/api/v1/backups", &m.backups).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["running"], false);
    assert_eq!(m.asked(2).await.len(), 2);
}
