//! Slow operations as jobs: how far they are, their answer, and what becomes
//! of them without the client. Needs `just db-up`.

use crate::common;

use std::sync::Arc;

use axum::http::StatusCode;
use common::household::H;
use common::{Call, Response, call};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::remote_ai::{Fake, spend, with_remote};
use crate::staging::{Set, create, id};

async fn job(pool: &PgPool, h: &H, id: &str) -> Value {
    h.send(pool, "GET", &format!("/api/v1/jobs/{id}"), None)
        .await
        .body
}

/// A job, once `is` says so.
async fn until(pool: &PgPool, h: &H, id: &str, is: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let j = job(pool, h, id).await;
        if is(&j) {
            return j;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("never: {}", job(pool, h, id).await);
}

fn upload<'a>(pool: &'a PgPool, h: &H, s: &api::Suggestions) -> Call<'a> {
    let path = "/api/v1/staging/files?file_name=card.csv&account_id=";
    call(pool, "POST", format!("{path}{}", h.alex_credit))
        .token(&h.t)
        .bytes("Date,Description,Amount\n03/01/2026,CAFE,-4.50\n03/02/2026,BOOKS,-7.25\n")
        .suggestions(s.clone())
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_slow_operation_says_how_far_it_is(pool: PgPool) {
    let h = H::new(&pool).await;
    let fake = Arc::new(Fake::default());
    let s = with_remote(&fake);
    let asking = fake.gate.lock().await;
    let start = async || -> Response {
        let r = upload(&pool, &h, &s)
            .header("prefer", "respond-async, wait=0")
            // As the app does.
            .header("idempotency-key", &id().to_string())
            .send_only()
            .await;
        assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
        r
    };
    let r = start().await;
    let at = until(&pool, &h, &r.id(), |j| j["phase"] == "asking").await;
    assert_eq!(
        (&at["kind"], &at["file_name"], &at["done"], &at["total"]),
        (&json!("upload"), &json!("card.csv"), &json!(0), &json!(2)),
        "{at}"
    );
    // Pressed twice, it's the same one.
    assert_eq!(start().await.id(), r.id());
    let running = h.send(&pool, "GET", "/api/v1/jobs?running=true", None);
    assert_eq!(running.await.body.as_array().unwrap().len(), 1);

    drop(asking);
    let done = until(&pool, &h, &r.id(), |j| j["answer"].is_object()).await;
    let answer = &done["answer"];
    assert_eq!(answer["status"], json!(201), "{done}");
    let set = answer["body"]["id"].as_str().unwrap();
    let now = h
        .send(&pool, "GET", &format!("/api/v1/staging/{set}"), None)
        .await;
    assert_eq!(answer["etag"], json!(now.etag()));
    let all = h.send(&pool, "GET", "/api/v1/staging", None).await;
    assert_eq!(all.body["items"].as_array().unwrap().len(), 1);
    s.settled().await;
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_quick_one_is_answered_at_once(pool: PgPool) {
    let h = H::new(&pool).await;
    let set = Set::new(&pool, &h).await;
    set.edit(json!([create(
        "category",
        &id(),
        &json!({ "name": "Toys" })
    )]))
    .await;
    let etag = set.get().await.etag();
    let r = call(&pool, "POST", format!("{}/commit", set.path))
        .token(&h.t)
        .if_match(&etag)
        .header("prefer", "respond-async, wait=20")
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["changes"], json!(1));
    // Its answer can be read later too.
    let subject = set.path.rsplit('/').next().unwrap();
    let path = format!("/api/v1/jobs?subject={subject}");
    let jobs = h.send(&pool, "GET", &path, None).await.body;
    assert_eq!(jobs.as_array().unwrap().len(), 1, "{jobs}");
    assert_eq!(
        (&jobs[0]["kind"], &jobs[0]["version"], &jobs[0]["answer"]),
        (
            &json!("commit"),
            &json!(etag),
            &json!({ "status": 200, "body": r.body })
        )
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_restart_ends_it(pool: PgPool) {
    let h = H::new(&pool).await;
    let set = Set::new(&pool, &h).await;
    let subject = set.path.rsplit('/').next().unwrap();
    let job_id = uuid::Uuid::now_v7();
    let new = store::jobs::NewJob {
        id: job_id,
        request: "a commit",
        kind: "commit",
        subject: Some(subject),
        version: Some(1),
        file_name: None,
    };
    assert!(store::jobs::start(&pool, &new).await.unwrap());
    assert!(!store::jobs::start(&pool, &new).await.unwrap());
    api::jobs::interrupted(&pool).await;
    let j = job(&pool, &h, &job_id.to_string()).await;
    assert_eq!(j["answer"]["status"], json!(500), "{j}");
    assert_eq!(
        j["answer"]["body"]["title"],
        "The server restarted before this finished"
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_evaluation_can_be_stopped(pool: PgPool) {
    let h = H::new(&pool).await;
    for day in ["2026-02-01", "2026-03-01", "2026-04-01"] {
        spend(&pool, &h, day, "CORNER CAFE").await;
    }
    let fake = Arc::new(Fake::default());
    let s = with_remote(&fake);
    let evaluate = async |months: u8, prefer: &str| {
        call(&pool, "POST", "/api/v1/suggesters/evaluations")
            .token(&h.t)
            .suggestions(s.clone())
            .header("prefer", prefer)
            .json(json!({ "months": months, "remote": true, "local": [], "questions": [] }))
            .send_only()
            .await
    };
    let asking = fake.gate.lock().await;
    let r = evaluate(1, "respond-async, wait=0").await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    until(&pool, &h, &r.id(), |j| j["phase"] == "months").await;
    // One at a time.
    let other = evaluate(2, "").await;
    assert_eq!(other.status, StatusCode::CONFLICT, "{}", other.body);

    let path = format!("/api/v1/jobs/{}", r.id());
    let stop = h.send(&pool, "DELETE", &path, None).await;
    assert_eq!(stop.status, StatusCode::NO_CONTENT, "{}", stop.body);
    drop(asking);
    let j = until(&pool, &h, &r.id(), |j| j["answer"].is_object()).await;
    assert_eq!(j["answer"]["body"]["title"], "Stopped", "{j}");
    let list = h.send(&pool, "GET", "/api/v1/suggesters/evaluations", None);
    assert_eq!(list.await.body["items"], json!([]));
    let again = h.send(&pool, "DELETE", &path, None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}
