//! Upgrading a live database (design §14.3): what a migration changes is
//! recorded, what it didn't declare cancels everything, and so does a
//! failure. Needs the dev database: `just db-up`.

use serde_json::{Value, json};
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::{AssertSqlSafe, PgPool, SqlSafeStr};
use store::{installation, upgrade};

/// The migrations up to 34, and then these.
fn with(sql: &[&str]) -> Migrator {
    let ours = store::MIGRATOR.iter().filter(|m| m.version <= 34).cloned();
    let more = (35..).zip(sql).map(|(version, sql)| {
        Migration::new(
            version,
            format!("test {version}").into(),
            MigrationType::Simple,
            AssertSqlSafe((*sql).to_owned()).into_sql_str(),
            false,
        )
    });
    Migrator::with_migrations(ours.chain(more).collect())
}

/// A database at 34: Alex's checking, two groceries of 10 and 20 on
/// Mar 1 and 2, and a balance check.
async fn live(pool: &PgPool) {
    upgrade::run(pool, &with(&[]), "1.0.0", None).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO party (id, name, kind)
             VALUES ('00000000-0000-0000-0000-000000000001', 'Alex', 'person'),
                    ('00000000-0000-0000-0000-000000000002', 'Sam', 'person');
         INSERT INTO commodity (id, code, kind, precision)
             VALUES ('00000000-0000-0000-0000-0000000000a1', 'USD', 'fiat', 2);
         INSERT INTO category (id, name) VALUES ('00000000-0000-0000-0000-0000000000f1', 'Food');
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
             ('00000000-0000-0000-0000-0000000000b1', 'Checking', 'checking',
              '00000000-0000-0000-0000-000000000001', true);
         INSERT INTO counterparty (id, name)
             VALUES ('00000000-0000-0000-0000-0000000000c1', 'Grocer');
         INSERT INTO tag (id, name) VALUES ('00000000-0000-0000-0000-0000000000d9', 'home');
         INSERT INTO import_batch (id, kind)
             VALUES ('00000000-0000-0000-0000-0000000000e1', 'manual');
         INSERT INTO transaction (id, date, description, import_batch_id) VALUES
             ('00000000-0000-0000-0000-0000000000d1', '2026-03-01', 'Shop',
              '00000000-0000-0000-0000-0000000000e1'),
             ('00000000-0000-0000-0000-0000000000d2', '2026-03-02', 'Shop again',
              '00000000-0000-0000-0000-0000000000e1');
         INSERT INTO transaction_tag SELECT id, '00000000-0000-0000-0000-0000000000d9'
             FROM transaction;
         INSERT INTO split (transaction_id, position, from_account_id, from_commodity_id,
                 from_quantity, to_counterparty_id, to_commodity_id, to_quantity, purpose_id,
                 category_id)
             SELECT id, 0, '00000000-0000-0000-0000-0000000000b1',
                 '00000000-0000-0000-0000-0000000000a1', 10 * extract(day FROM date)::int,
                 '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0000-0000000000a1',
                 10 * extract(day FROM date)::int, '00000000-0000-0000-0000-000000000001',
                 '00000000-0000-0000-0000-0000000000f1' FROM transaction;
         INSERT INTO balance_check (id, account_id, commodity_id, date, balance, source)
             VALUES ('00000000-0000-0000-0000-0000000000e9',
                     '00000000-0000-0000-0000-0000000000b1',
                     '00000000-0000-0000-0000-0000000000a1', '2026-03-02', -30, 'user');",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn text(pool: &PgPool, sql: &'static str) -> Option<String> {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Everything in the database but the record of failures.
async fn contents(pool: &PgPool) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables
         WHERE schemaname = 'public' AND tablename <> 'upgrade' ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut all = vec![];
    for t in tables {
        let sql = format!("SELECT '{t} ' || r::text FROM \"{t}\" r ORDER BY 1");
        let rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(sql))
            .fetch_all(pool)
            .await
            .unwrap();
        all.push(t);
        all.extend(rows);
    }
    all
}

/// Runs it over live data; it must fail, saying `why`, and change nothing.
async fn refuses(pool: &PgPool, sql: &str, why: &str) {
    let before = contents(pool).await;
    let err = upgrade::run(pool, &with(&[sql]), "2.0.0", None)
        .await
        .expect_err(sql)
        .to_string();
    assert!(err.contains(why), "{sql}: {err}");
    assert_eq!(contents(pool).await, before, "{sql}");
    let recorded = text(pool, "SELECT error FROM upgrade ORDER BY id DESC LIMIT 1").await;
    assert_eq!(recorded, Some(err));
}

async fn rows(pool: &PgPool, table: &str) -> Vec<Value> {
    sqlx::query_scalar(
        "SELECT jsonb_build_array(action, key, before, after) FROM upgrade_row
         WHERE table_name = $1 ORDER BY id",
    )
    .bind(table)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = false)]
async fn records_every_row_with_old_and_new_values(pool: PgPool) {
    live(&pool).await;
    let m = with(&[
        // Rows changed, added, deleted and cascading, and a changed schema.
        "SELECT migration_changes('party', '{name}');
         SELECT migration_changes('category', adds => true);
         SELECT migration_changes('tag', deletes => true);
         SELECT migration_changes('transaction_tag', deletes => true);
         SELECT migration_changes('deleted_row', adds => true);
         UPDATE party SET name = 'Alexis' WHERE name = 'Alex';
         UPDATE party SET name = name;
         ALTER TABLE party ADD COLUMN note text;
         SELECT migration_changes('party', '{note}');
         UPDATE party SET note = 'hi' WHERE name = 'Sam';
         INSERT INTO category (id, name)
             VALUES ('00000000-0000-0000-0000-0000000000f2', 'Fun');
         DELETE FROM transaction_tag;
         DELETE FROM tag;
         CREATE TABLE shelf (id int PRIMARY KEY, name text);
         INSERT INTO shelf VALUES (1, 'top');",
        // Values about to be dropped.
        "SELECT migration_drops('party', 'note');
         ALTER TABLE party DROP COLUMN note;
         SELECT migration_drops('shelf');
         DROP TABLE shelf;",
    ]);
    let plan = upgrade::run(&pool, &m, "2.0.0", Some("before.dump"))
        .await
        .unwrap();
    assert_eq!(plan.pending, [35, 36]);

    let alex = json!({ "id": "00000000-0000-0000-0000-000000000001" });
    let sam = json!({ "id": "00000000-0000-0000-0000-000000000002" });
    assert_eq!(
        rows(&pool, "party").await,
        [
            json!(["change", alex, { "name": "Alex" }, { "name": "Alexis" }]),
            json!(["change", sam, { "note": null }, { "note": "hi" }]),
            json!(["drop", alex, { "note": null }, null]),
            json!(["drop", sam, { "note": "hi" }, null]),
        ]
    );
    let shelf = json!({ "id": 1, "name": "top" });
    assert_eq!(
        rows(&pool, "shelf").await,
        [
            json!(["add", { "id": 1 }, null, shelf]),
            json!(["drop", { "id": 1 }, shelf, null])
        ]
    );
    let gone = rows(&pool, "transaction_tag").await;
    assert_eq!(gone.len(), 2);
    assert_eq!(gone[0][0], "delete");
    assert!(gone[0][2]["tag_id"].is_string(), "the whole row: {gone:?}");
    let counts: Vec<Value> =
        sqlx::query_scalar("SELECT counts FROM upgrade_migration WHERE version > 34 ORDER BY 1")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(counts.len(), 2);
    let first: Value =
        sqlx::query_scalar("SELECT counts FROM upgrade_migration WHERE version = 35")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(first["party"], json!({ "change": 2 }));
    assert_eq!(first["tag"], json!({ "delete": 1 }));
    let of = "SELECT release || ' ' || backup FROM upgrade WHERE NOT failed";
    assert_eq!(text(&pool, of).await.as_deref(), Some("2.0.0 before.dump"));

    // Nothing stays on the tables, and nothing runs twice.
    let left = "SELECT count(*)::text FROM pg_trigger WHERE tgname LIKE 'migration_%'";
    assert_eq!(text(&pool, left).await.as_deref(), Some("0"));
    let again = upgrade::run(&pool, &m, "2.0.0", None).await.unwrap();
    assert!(again.pending.is_empty());
    let upgrades = "SELECT count(*)::text FROM upgrade";
    assert_eq!(text(&pool, upgrades).await.as_deref(), Some("1"));
}

#[sqlx::test(migrations = false)]
async fn what_it_does_not_declare_cancels(pool: PgPool) {
    live(&pool).await;
    for (sql, why) in [
        (
            "UPDATE split SET purpose_id = '00000000-0000-0000-0000-000000000002'",
            "changes split.purpose_id in 2",
        ),
        (
            "SELECT migration_changes('split', '{category_id}');
          UPDATE split SET category_id = category_id, description = 'x'",
            "changes split.description in 2",
        ),
        (
            "SELECT migration_changes('category', '{name}');
          INSERT INTO category (id, name) VALUES (gen_random_uuid(), 'Fun')",
            "adds 1 to category",
        ),
        // What goes along with it counts too.
        (
            "SELECT migration_changes('transaction', deletes => true);
          SELECT migration_expects('balances', 'test');
          DELETE FROM transaction WHERE description = 'Shop'",
            "deletes 1 from split",
        ),
        (
            "ALTER TABLE party DROP COLUMN kind",
            "drops or retypes party.kind",
        ),
        (
            "ALTER TABLE transaction ALTER COLUMN description TYPE varchar(3)
              USING left(description, 3)",
            "drops or retypes transaction.description",
        ),
        ("ALTER TABLE tag RENAME TO label", "drops tag"),
        ("DROP TABLE transaction_tag", "drops transaction_tag"),
        ("TRUNCATE transaction_tag", "can't be recorded: use DELETE"),
        // Ways around the record.
        (
            "ALTER TABLE split DISABLE TRIGGER ALL; UPDATE split SET description = 'x'",
            "removed what records changes to split",
        ),
        (
            "DROP TRIGGER migration_record ON split; UPDATE split SET description = 'x'",
            "removed what records changes to split",
        ),
        (
            "SET LOCAL session_replication_role = replica; UPDATE split SET description = 'x'",
            "changes split.description in 2",
        ),
    ] {
        refuses(&pool, sql, why).await;
    }
}

#[sqlx::test(migrations = false)]
async fn balances_and_checks_stay_unless_it_says_why(pool: PgPool) {
    live(&pool).await;
    let amount = "SELECT migration_changes('split', '{from_quantity,to_quantity}');
                  UPDATE split SET from_quantity = 11, to_quantity = 11 WHERE from_quantity = 10;";
    refuses(
        &pool,
        amount,
        "would change balances: Checking on 2026-03-01, by -1",
    )
    .await;
    refuses(
        &pool,
        "SELECT migration_changes('transaction', '{date}');
         UPDATE transaction SET date = '2026-02-28' WHERE date = '2026-03-01'",
        "on 2026-02-28, by -10; Checking",
    )
    .await;
    let check = "SELECT migration_changes('balance_check', '{balance}');
                 UPDATE balance_check SET balance = -31;";
    refuses(&pool, check, "would change balance checks").await;

    // The next one is compared with what the expected change left.
    let expected = format!(
        "SELECT migration_expects('balances', 'cents were lost');
         SELECT migration_expects('balance_checks', 'so were the bank''s');
         {amount}{check}"
    );
    let same = "SELECT migration_changes('split', '{description}');
                UPDATE split SET description = 'ok'";
    upgrade::run(&pool, &with(&[&expected, same]), "2.0.0", None)
        .await
        .unwrap();
    let why = "SELECT declared -> 0 ->> 'reason' FROM upgrade_migration WHERE version = 35";
    assert_eq!(text(&pool, why).await.as_deref(), Some("cents were lost"));
}

#[sqlx::test(migrations = false)]
async fn one_failure_cancels_every_migration(pool: PgPool) {
    live(&pool).await;
    let before = contents(&pool).await;
    let good = "SELECT migration_changes('party', '{name}'); UPDATE party SET name = name || '!'";
    let bad = with(&[good, "SELECT 1 / 0"]);
    for _ in 0..2 {
        let e = upgrade::run(&pool, &bad, "2.0.0", Some("a.dump"))
            .await
            .unwrap_err();
        assert!(
            e.to_string().contains("35") || e.to_string().contains("36"),
            "{e}"
        );
    }
    assert_eq!(contents(&pool).await, before);
    // Failing the same way again is one record.
    let seen = "SELECT count(*) || ' ' || max(attempts) FROM upgrade WHERE failed";
    assert_eq!(text(&pool, seen).await.as_deref(), Some("1 2"));
    let mut db = pool.acquire().await.unwrap();
    // Fixed, it runs; the release before still knows the database until then.
    let old = upgrade::plan(&mut db, &with(&[])).await.unwrap();
    assert!(old.pending.is_empty());
    upgrade::run(&pool, &with(&[good]), "2.0.1", None)
        .await
        .unwrap();
    assert!(matches!(
        upgrade::plan(&mut db, &with(&[])).await,
        Err(upgrade::Error::Newer(35))
    ));
    // An applied migration that was edited since.
    assert!(upgrade::plan(&mut db, &with(&["SELECT 2"])).await.is_err());
}

/// The upgrade that brings the record lists the migrations it ran.
#[sqlx::test(migrations = false)]
async fn the_first_recorded_upgrade(pool: PgPool) {
    let old: Vec<Migration> = store::MIGRATOR
        .iter()
        .filter(|m| m.version <= 32)
        .cloned()
        .collect();
    let old = Migrator::with_migrations(old);
    upgrade::run(&pool, &old, "0.9.0", None).await.unwrap();
    let m = with(&["SELECT migration_changes('party', adds => true);
                    INSERT INTO party (id, name, kind) VALUES (gen_random_uuid(), 'Alex', 'person')"]);
    upgrade::run(&pool, &m, "1.0.0", None).await.unwrap();
    let listed: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT version, counts IS NOT NULL FROM upgrade_migration ORDER BY version",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(listed, [(33, false), (34, false), (35, true)]);
}

/// Old values and errors go with the undo data; what ran, and how much it
/// changed, stays.
#[sqlx::test(migrations = false)]
async fn old_values_expire(pool: PgPool) {
    live(&pool).await;
    refuses(&pool, "DROP TABLE split", "split").await;
    let good = "SELECT migration_changes('party', '{name}'); UPDATE party SET name = name || '!'";
    upgrade::run(&pool, &with(&[good]), "2.0.0", None)
        .await
        .unwrap();
    let mut db = pool.acquire().await.unwrap();
    let now = time::OffsetDateTime::now_utc();
    store::undo::expire(&mut db, now - time::Duration::days(1))
        .await
        .unwrap();
    assert_eq!(rows(&pool, "party").await.len(), 2);
    store::undo::expire(&mut db, now + time::Duration::days(1))
        .await
        .unwrap();
    assert!(rows(&pool, "party").await.is_empty());
    let kept = "SELECT count(*) || ' ' || count(error) FROM upgrade";
    assert_eq!(text(&pool, kept).await.as_deref(), Some("2 0"));
    let counts = "SELECT counts::text FROM upgrade_migration WHERE version = 35";
    assert_eq!(
        text(&pool, counts).await.as_deref(),
        Some(r#"{"party": {"change": 2}}"#)
    );
}

/// The real migrations stay inside the upgrade's transaction.
#[test]
fn none_leaves_the_transaction() {
    for m in store::MIGRATOR.iter() {
        assert!(!m.no_tx, "{}", m.version);
        for line in m.sql.as_str().lines() {
            let word = line.trim().trim_end_matches(';').to_uppercase();
            assert!(
                !matches!(word.as_str(), "COMMIT" | "ROLLBACK"),
                "{}: {line}",
                m.version
            );
        }
    }
}

#[sqlx::test(migrations = false)]
async fn remembers_what_ran_and_what_failed(pool: PgPool) {
    let known = async || installation::read(&pool).await.unwrap();
    assert_eq!(known().await, installation::Installation::default());
    installation::runs(&pool, "1.0.0", "1.0.0").await.unwrap();
    for n in 1..=2 {
        installation::trying(&pool, "2.0.0", Some("a.dump"))
            .await
            .unwrap();
        let tried = known().await.tried.unwrap();
        assert_eq!((tried.cut_short, tried.failure), (n, None));
    }
    installation::failed(&pool, "2.0.0", None, "check")
        .await
        .unwrap();
    // The release before running again doesn't undo that.
    installation::runs(&pool, "1.0.0", "1.0.0").await.unwrap();
    let now = known().await;
    let tried = now.tried.unwrap();
    assert_eq!(now.ran.as_deref(), Some("1.0.0"));
    assert_eq!(tried.release, "2.0.0");
    assert_eq!(tried.backup.as_deref(), Some("a.dump"));
    assert_eq!(
        (tried.cut_short, tried.failure.as_deref()),
        (0, Some("check"))
    );

    installation::runs(&pool, "2.0.0", "1.9.0").await.unwrap();
    let now = known().await;
    assert_eq!((now.ran.as_deref(), now.tried), (Some("2.0.0"), None));
    assert_eq!(now.needs.as_deref(), Some("1.9.0"));
}
