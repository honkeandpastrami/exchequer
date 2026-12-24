//! `/api/v1/backups`, and when the server asks for backups, against a
//! stand-in backup manager. Needs `just db-up`.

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

/// What the stand-in says of its backups, and what it was asked for.
#[derive(Clone)]
struct Manager {
    status: Arc<Mutex<Value>>,
    asked: Arc<Mutex<Vec<String>>>,
    backups: api::Backups,
}

impl Manager {
    /// With its newest backup `newest` ago (or none).
    async fn new(newest: Option<time::Duration>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            backup_client::Client::new(&format!("http://{}", listener.local_addr().unwrap()));
        let pace = Duration::from_millis(50);
        let m = Self {
            status: Arc::new(Mutex::new(status(newest))),
            asked: Arc::default(),
            backups: api::Backups::paced(client, pace, pace),
        };
        let (said, heard) = (m.status.clone(), m.asked.clone());
        let app = axum::Router::new()
            .route(
                "/status",
                get(move || async move { Json(said.lock().unwrap().clone()) }),
            )
            .route(
                "/backups",
                post(move |Json(r): Json<Value>| async move {
                    let reason = r["reason"].as_str().unwrap().to_owned();
                    heard.lock().unwrap().push(reason.clone());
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
    let newest = newest
        .map(|d| json!({ "file": "exchequer-x.dump", "at": ago(d), "bytes": 1000, "schema": 33 }));
    json!({ "local": { "newest": newest, "last_failure": null, "count": 1, "bytes": 1000,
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
    let r = read(&pool, &h.t, &api::Backups::new(nobody)).await;
    assert_eq!(r["state"], "unreachable");
    assert!(r["last_failure"]["error"].is_string());

    // Changes waiting for a backup are fine for 2 days.
    let m = Manager::new(Some(time::Duration::days(5))).await;
    changed(&pool, time::Duration::hours(47)).await;
    let r = read(&pool, &h.t, &m.backups).await;
    assert_eq!(r["state"], "ok", "{r}");
    assert!(r["unsaved_since"].is_string());
    assert_eq!(r["last_backup"]["bytes"], 1000);
    assert_eq!(r["stored"]["max_bytes"], 5000);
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
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn asked_when_changes_wait_a_day(pool: PgPool) {
    new_token(&pool).await;
    H::new(&pool).await;
    for (newest, want) in [(Some(23), 0), (Some(25), 1), (None, 1)] {
        let m = Manager::new(newest.map(time::Duration::hours)).await;
        let run = tokio::spawn(m.backups.clone().run(pool.clone()));
        // It failed, and isn't tried again at once.
        assert_eq!(m.asked(want).await, vec!["changes"; want], "{newest:?}");
        run.abort();
    }
    // Nothing changed.
    changed(&pool, time::Duration::days(9)).await;
    let m = Manager::new(Some(time::Duration::days(5))).await;
    let run = tokio::spawn(m.backups.clone().run(pool.clone()));
    assert!(m.asked(0).await.is_empty());
    run.abort();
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
    let m = Manager::new(Some(time::Duration::ZERO)).await;
    let run = tokio::spawn(m.backups.clone().run(pool.clone()));
    let send = async |method: &str, path: &str, etag: &str, body: Value| {
        let c = call(&pool, method, path).token(&h.t).backups(&m.backups);
        c.if_match(etag).json(body).send().await
    };

    let r = call(&pool, "POST", "/api/v1/imports?file_name=a.ofx")
        .token(&h.t)
        .backups(&m.backups)
        .bytes(OFX)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let path = format!("/api/v1/imports/{}", r.id());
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
