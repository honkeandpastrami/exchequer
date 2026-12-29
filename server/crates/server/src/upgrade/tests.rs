//! Against a stand-in backup manager. Needs `just db-up`.

use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use axum::routing::post;
use serde_json::{Value, json};
use sqlx::migrate::{Migration, Migrator};
use tokio::sync::Mutex;

use backup_client::Reason;
use store::installation::Tried;

use super::*;

/// Backs up as `1.dump`, `2.dump`…, or fails.
#[derive(Clone, Default)]
struct Manager {
    made: Arc<Mutex<u32>>,
    /// When the newest was made.
    at: Arc<Mutex<Option<OffsetDateTime>>>,
    /// How long each takes to write.
    slow: std::time::Duration,
    fails: bool,
}

impl Manager {
    /// Like the real one: finishes even if whoever asked is gone, and shares
    /// a backup made since `since`.
    async fn back_up(&self, since: OffsetDateTime) -> Value {
        let mut at = self.at.lock().await;
        if at.is_none_or(|at| at < since) {
            *at = Some(OffsetDateTime::now_utc());
            tokio::time::sleep(self.slow).await;
            *self.made.lock().await += 1;
        }
        let n = *self.made.lock().await;
        json!({ "file": format!("{n}.dump"), "at": "2026-03-01T00:00:00Z", "bytes": 1,
                "schema": 33, "location": "local" })
    }

    async fn client(&self) -> Client {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = self.clone();
        let app = axum::Router::new().route(
            "/backups",
            post(move |Json(r): Json<backup_client::Request>| async move {
                assert_eq!(r.reason, Reason::Migration);
                if asked.fails {
                    let failed = json!({ "at": "2026-03-01T00:00:00Z",
                        "reason": "migration", "error": "disk full" });
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(failed));
                }
                let done = tokio::spawn(async move { asked.back_up(r.since.unwrap()).await });
                (StatusCode::OK, Json(done.await.unwrap()))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Client::new(&url)
    }
}

fn up_to(version: i64) -> Migrator {
    let some: Vec<Migration> = store::MIGRATOR
        .iter()
        .filter(|m| m.version <= version)
        .cloned()
        .collect();
    Migrator::with_migrations(some)
}

/// Release `release`, which knows the migrations up to `version`.
fn upgrade_to(pool: &PgPool, version: i64, release: &str, manager: Option<Client>) -> Arc<Upgrade> {
    Arc::new(Upgrade {
        pool: pool.clone(),
        migrator: Box::leak(Box::new(up_to(version))),
        release: release.to_owned(),
        manager,
        versions: Versions::parse("34 4.0.0 4.0.2,33 3.6.0 3.7.3"),
        gate: Gate::new(release),
    })
}

/// An upgrade that fails: a migration nothing can run.
fn broken(pool: &PgPool, release: &str, manager: Client) -> Arc<Upgrade> {
    let mut all: Vec<Migration> = up_to(33).iter().cloned().collect();
    all.push(Migration::new(
        34,
        "broken".into(),
        sqlx::migrate::MigrationType::Simple,
        sqlx::SqlStr::from_static("SELECT 'secret'::int"),
        false,
    ));
    let migrator: &'static Migrator = Box::leak(Box::new(Migrator::with_migrations(all)));
    let mut u = Arc::into_inner(upgrade_to(pool, 33, release, Some(manager))).unwrap();
    u.migrator = migrator;
    Arc::new(u)
}

async fn applied(pool: &PgPool) -> Option<i64> {
    let mut db = pool.acquire().await.unwrap();
    upgrade::plan(&mut db, &store::MIGRATOR)
        .await
        .unwrap()
        .applied
}

async fn tried(pool: &PgPool) -> Option<Tried> {
    installation::read(pool).await.unwrap().tried
}

/// Starts it, and returns what it shows once it gave up.
async fn fails(u: &Arc<Upgrade>) -> Phase {
    tokio::spawn(u.clone().finish());
    settled(u).await
}

async fn settled(u: &Arc<Upgrade>) -> Phase {
    for _ in 0..400 {
        match u.gate.phase() {
            Some(Phase::Updating { .. }) => {}
            Some(p) => return p,
            None => panic!("open"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("still updating");
}

async fn press(gate: &Gate) {
    let req = axum::extract::Request::post("/try-again")
        .body(axum::body::Body::empty())
        .unwrap();
    let res = tower::ServiceExt::oneshot(gate.router(), req)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
}

fn failed(why: Why, works_with: &str) -> Phase {
    Phase::Failed {
        why,
        works_with: Some(works_with.to_owned()),
    }
}

#[sqlx::test(migrations = false)]
async fn nothing_runs_without_a_backup(pool: PgPool) {
    // An empty database has nothing to back up.
    upgrade_to(&pool, 33, "1", None).finish().await;
    assert_eq!(
        installation::read(&pool).await.unwrap().ran.as_deref(),
        Some("1")
    );
    let u = upgrade_to(&pool, 34, "2", None);
    assert_eq!(fails(&u).await, failed(Why::NoManager, "1"));
    let full = Manager {
        fails: true,
        ..Manager::default()
    };
    let u = upgrade_to(&pool, 34, "2", Some(full.client().await));
    assert_eq!(fails(&u).await, failed(Why::Backup, "1"));
    assert_eq!(applied(&pool).await, Some(33));

    // A failed backup is tried again at the next start.
    let works = Manager::default();
    let client = works.client().await;
    upgrade_to(&pool, 34, "2", Some(client.clone()))
        .finish()
        .await;
    assert_eq!(applied(&pool).await, Some(34));
    let known = installation::read(&pool).await.unwrap();
    assert_eq!((known.ran.as_deref(), known.tried), (Some("2"), None));
    let backup: String = sqlx::query_scalar("SELECT backup FROM upgrade")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(backup, "1.dump");
    // Nothing pending, nothing to back up.
    upgrade_to(&pool, 34, "3", Some(client)).finish().await;
    assert_eq!(*works.made.lock().await, 1);
}

/// A restart shows the failure again; *Try again* tries, with the same backup.
#[sqlx::test(migrations = false)]
async fn a_failed_upgrade_waits_to_be_asked(pool: PgPool) {
    upgrade_to(&pool, 33, "1", None).finish().await;
    let m = Manager::default();
    let u = broken(&pool, "2", m.client().await);
    assert_eq!(fails(&u).await, failed(Why::Migration, "1"));
    let first = tried(&pool).await.unwrap();
    assert_eq!(first.backup.as_deref(), Some("1.dump"));
    assert_eq!(applied(&pool).await, Some(33));

    let u = broken(&pool, "2", m.client().await);
    assert_eq!(fails(&u).await, failed(Why::Migration, "1"));
    assert_eq!(tried(&pool).await.unwrap().at, first.at, "not tried");

    press(&u.gate).await;
    assert_eq!(settled(&u).await, failed(Why::Migration, "1"));
    assert!(tried(&pool).await.unwrap().at > first.at, "tried");
    assert_eq!(*m.made.lock().await, 1);

    // Another release isn't held back by it.
    upgrade_to(&pool, 34, "3", Some(m.client().await))
        .finish()
        .await;
    assert_eq!(applied(&pool).await, Some(34));
}

/// An upgrade cut short starts over by itself, but not forever.
#[sqlx::test(migrations = false)]
async fn a_cut_short_upgrade_is_tried_three_times(pool: PgPool) {
    upgrade_to(&pool, 33, "1", None).finish().await;
    let client = Manager::default().client().await;
    for _ in 0..CUT_SHORT {
        assert_eq!(applied(&pool).await, Some(33));
        installation::trying(&pool, "2", None).await.unwrap();
    }
    let u = upgrade_to(&pool, 34, "2", Some(client.clone()));
    assert_eq!(fails(&u).await, failed(Why::CutShort, "1"));
    sqlx::query("UPDATE installation SET cut_short = 2")
        .execute(&pool)
        .await
        .unwrap();
    upgrade_to(&pool, 34, "2", Some(client)).finish().await;
    assert_eq!(applied(&pool).await, Some(34));
}

#[sqlx::test(migrations = false)]
async fn an_older_server_leaves_a_newer_database_alone(pool: PgPool) {
    upgrade_to(&pool, 34, "2", None).finish().await;
    let u = upgrade_to(&pool, 33, "1", None);
    let needs = Some("4.0.0".to_owned());
    assert_eq!(fails(&u).await, Phase::TooOld { needs });
    let ran = installation::read(&pool).await.unwrap().ran;
    assert_eq!(ran.as_deref(), Some("2"));
}

#[test]
fn waits_longer_and_longer() {
    let waits: Vec<_> = (0..10).map(wait).collect();
    assert_eq!(waits[..5], [(1, 2), (2, 4), (4, 8), (8, 16), (16, 32)]);
    assert_eq!(waits[5..9], [(30, 64), (30, 128), (30, 256), (30, 300)]);
    assert_eq!(wait(u32::MAX), (30, 300));
}

/// No database yet: it says so and keeps trying.
#[tokio::test]
async fn waits_for_the_database() {
    let nowhere = sqlx::postgres::PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let u = upgrade_to(&nowhere, 33, "1", None);
    assert_eq!(fails(&u).await, Phase::NoDatabase);
}

/// A restarted server shares the backup its first start asked for, also one
/// still being written, unless something changed.
#[sqlx::test(migrations = false)]
async fn a_restart_shares_its_backup(pool: PgPool) {
    upgrade_to(&pool, 34, "1", None).finish().await;
    let m = Manager {
        slow: std::time::Duration::from_millis(500),
        ..Manager::default()
    };
    let client = m.client().await;
    let backup = async |release| {
        let u = upgrade_to(&pool, 34, release, Some(client.clone()));
        let Ok(file) = u.back_up().await else {
            panic!("no backup");
        };
        file
    };
    let cut = tokio::time::timeout(std::time::Duration::from_millis(250), backup("2")).await;
    assert!(cut.is_err(), "stopped while it's being written");
    assert_eq!(*m.made.lock().await, 0);
    assert_eq!(backup("2").await, "1.dump");
    assert_eq!(backup("2").await, "1.dump");
    assert_eq!(backup("3").await, "2.dump", "another release");
    sqlx::query(
        "INSERT INTO audit_log (id, at, action, entity, entity_id)
         VALUES (gen_random_uuid(), now(), 'create', 'party', gen_random_uuid())",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(backup("3").await, "3.dump", "something changed");
}
