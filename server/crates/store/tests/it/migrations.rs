//! Migrations over data, not just an empty database: production has rows
//! the newest migration must carry along. Needs the dev database:
//! `just db-up`.

use sqlx::PgPool;

/// Applies the migrations up to `version`, as the server would have.
async fn migrate_to(pool: &PgPool, version: i64) {
    for m in store::MIGRATOR.iter().filter(|m| m.version <= version) {
        sqlx::raw_sql(m.sql.clone())
            .execute(pool)
            .await
            .unwrap_or_else(|e| {
                panic!("{} {}: {e}", m.version, m.description);
            });
    }
}

async fn migrate_from(pool: &PgPool, version: i64) {
    for m in store::MIGRATOR.iter().filter(|m| m.version > version) {
        sqlx::raw_sql(m.sql.clone())
            .execute(pool)
            .await
            .unwrap_or_else(|e| {
                panic!("{} {}: {e}", m.version, m.description);
            });
    }
}

/// Every kind of token there was before sessions (0026) keeps working, as
/// what it is now.
#[sqlx::test(migrations = false)]
async fn tokens_become_sessions(pool: PgPool) {
    migrate_to(&pool, 25).await;
    sqlx::raw_sql(
        "INSERT INTO app_user (id, name) VALUES ('00000000-0000-0000-0000-00000000000a', 'Alex');
         INSERT INTO api_token (id, name, kind, secret_hash, user_id, expires_at, revoked_at)
         VALUES
           (gen_random_uuid(), 'Alex · web · a1b2c3', 'session', 'x',
            '00000000-0000-0000-0000-00000000000a', now() + interval '1 day', NULL),
           (gen_random_uuid(), 'Alex · cli on laptop · d4e5f6', 'cli', 'x',
            '00000000-0000-0000-0000-00000000000a', now() + interval '1 day', NULL),
           (gen_random_uuid(), 'backup', 'script', 'x',
            '00000000-0000-0000-0000-00000000000a', now() + interval '1 day', NULL),
           (gen_random_uuid(), 'Alex · web · 0f0f0f', 'session', 'x',
            '00000000-0000-0000-0000-00000000000a', now() + interval '1 day', now());
         INSERT INTO invite (id, user_id, secret_hash, expires_at, replace)
         VALUES (gen_random_uuid(), '00000000-0000-0000-0000-00000000000a', 'x',
                 now() + interval '1 hour', true);",
    )
    .execute(&pool)
    .await
    .unwrap();

    migrate_from(&pool, 25).await;

    let tokens: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT kind, name FROM api_token ORDER BY kind, name")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        tokens,
        [
            ("browser".into(), None),
            ("browser".into(), None),
            ("cli".into(), None),
            ("script".into(), Some("backup".into())),
        ]
    );
    let sessions = store::tokens::sessions(&pool).await.unwrap();
    assert_eq!(sessions.len(), 2, "the browser and the CLI signed in now");
    assert!(sessions.iter().all(|s| s.agent.is_none()));
}

/// Counterparties of yours called "Cash" or "Unknown" (any case) stay what
/// they are when the built-in Cash arrives (0031): same IDs, names and
/// splits, and the built-in is a row of its own.
#[sqlx::test(migrations = false)]
async fn cash_leaves_your_counterparties_alone(pool: PgPool) {
    migrate_to(&pool, 30).await;
    let ours = [
        ("00000000-0000-0000-0000-0000000000c1", "Cash"),
        ("00000000-0000-0000-0000-0000000000c2", "cash"),
        ("00000000-0000-0000-0000-0000000000c3", "CASH"),
        ("00000000-0000-0000-0000-0000000000c4", "Unknown"),
    ];
    sqlx::raw_sql(
        "INSERT INTO party VALUES ('00000000-0000-0000-0000-000000000001', 'Alex', 'person');
         INSERT INTO commodity VALUES ('00000000-0000-0000-0000-0000000000a1', 'USD', 'fiat', 2);
         INSERT INTO category (id, name) VALUES ('00000000-0000-0000-0000-0000000000f1', 'Travel');
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
             ('00000000-0000-0000-0000-0000000000b1', 'Checking', 'checking',
              '00000000-0000-0000-0000-000000000001', true);
         INSERT INTO counterparty (id, name) VALUES
             ('00000000-0000-0000-0000-0000000000c1', 'Cash'),
             ('00000000-0000-0000-0000-0000000000c2', 'cash'),
             ('00000000-0000-0000-0000-0000000000c3', 'CASH'),
             ('00000000-0000-0000-0000-0000000000c4', 'Unknown');
         INSERT INTO import_batch (id, kind)
             VALUES ('00000000-0000-0000-0000-0000000000e1', 'manual');
         INSERT INTO transaction (id, date, description, import_batch_id)
             VALUES ('00000000-0000-0000-0000-0000000000d1', '2026-03-14', 'ATM',
                     '00000000-0000-0000-0000-0000000000e1');
         INSERT INTO split (transaction_id, position,
                 from_account_id, from_commodity_id, from_quantity,
                 to_counterparty_id, to_commodity_id, to_quantity, purpose_id, category_id)
             SELECT '00000000-0000-0000-0000-0000000000d1', row_number() OVER (ORDER BY id),
                 '00000000-0000-0000-0000-0000000000b1',
                 '00000000-0000-0000-0000-0000000000a1', 10,
                 id, '00000000-0000-0000-0000-0000000000a1', 10,
                 '00000000-0000-0000-0000-000000000001',
                 '00000000-0000-0000-0000-0000000000f1'
             FROM counterparty WHERE system IS NULL;
         INSERT INTO rule_script (version, source)
             VALUES (1, 'fn classify(row, s) { s.counterparty(\"Cash\"); }');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let splits = "SELECT position::int, to_counterparty_id::text FROM split ORDER BY position";
    let before: Vec<(i32, Option<String>)> = sqlx::query_as(splits).fetch_all(&pool).await.unwrap();

    migrate_from(&pool, 30).await;

    let mine: Vec<(String, String)> =
        sqlx::query_as("SELECT id::text, name FROM counterparty WHERE system IS NULL ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        mine,
        ours.map(|(id, name)| (id.to_owned(), name.to_owned()))
    );
    let after: Vec<(i32, Option<String>)> = sqlx::query_as(splits).fetch_all(&pool).await.unwrap();
    assert_eq!(after, before);

    let cash = store::counterparties::cash(&pool).await.unwrap().unwrap();
    assert!(ours.iter().all(|(id, _)| cash.to_string() != *id));
    let names = store::rules::names(&mut pool.acquire().await.unwrap())
        .await
        .unwrap();
    assert_eq!(names.cash, Some(cash));
    // The script's "Cash" is still yours: names are your counterparties only.
    let cashes: Vec<String> = names
        .counterparties
        .iter()
        .filter(|c| c.1 == "Cash")
        .map(|c| c.0.to_string())
        .collect();
    assert_eq!(cashes, [ours[0].0]);

    // Yours stay unique among themselves.
    let dup = sqlx::query("INSERT INTO counterparty (id, name) VALUES (gen_random_uuid(), 'Cash')")
        .execute(&pool)
        .await;
    assert!(dup.is_err());
}

/// Cash isn't an account: an account of kind `cash` stops 0031, naming it,
/// and nothing is changed for you.
#[sqlx::test(migrations = false)]
async fn a_cash_account_stops_the_upgrade(pool: PgPool) {
    migrate_to(&pool, 30).await;
    sqlx::raw_sql(
        "INSERT INTO party VALUES ('00000000-0000-0000-0000-000000000001', 'Alex', 'person');
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
             (gen_random_uuid(), 'Wallet', 'cash', '00000000-0000-0000-0000-000000000001', true);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let cash = store::MIGRATOR.iter().find(|m| m.version == 31).unwrap();
    let err = sqlx::raw_sql(cash.sql.clone())
        .execute(&pool)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("accounts of kind cash: Wallet"), "{err}");
    let kind: String = sqlx::query_scalar("SELECT kind FROM account")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kind, "cash");

    sqlx::raw_sql("UPDATE account SET kind = 'other'")
        .execute(&pool)
        .await
        .unwrap();
    migrate_from(&pool, 30).await;
}
