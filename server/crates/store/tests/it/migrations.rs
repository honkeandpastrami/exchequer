//! Migrations over data, not just an empty database: production has rows
//! the newest migration must carry along. Needs the dev database:
//! `just db-up`.

use sqlx::PgPool;
use sqlx::migrate::Migrator;
use store::upgrade;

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

/// Applies the migrations up to `version` as the server does, recorded and
/// checked.
async fn upgrade_to(pool: &PgPool, version: i64) -> Result<(), upgrade::Error> {
    let these = store::MIGRATOR.iter().filter(|m| m.version <= version);
    let these = Migrator::with_migrations(these.cloned().collect());
    upgrade::run(pool, &these, "1.0.0", None).await.map(|_| ())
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

/// *Reconciliation* adjustments with and without a balance check.
async fn orphan_reconciliations(pool: &PgPool) {
    // t1 has its check. t2 and t3 are of one day: one check. t4 is in another
    // commodity that day, t5 beside an expense, t6 on another account.
    sqlx::raw_sql(
        "INSERT INTO party (id, name, kind)
             VALUES ('00000000-0000-0000-0000-000000000001', 'Alex', 'person');
         INSERT INTO commodity (id, code, kind, precision) VALUES
             ('00000000-0000-0000-0000-0000000000a1', 'USD', 'fiat', 2),
             ('00000000-0000-0000-0000-0000000000a2', 'EUR', 'fiat', 2);
         INSERT INTO category (id, name) VALUES ('00000000-0000-0000-0000-0000000000f1', 'Travel');
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
             ('00000000-0000-0000-0000-0000000000b1', 'Card', 'credit_card',
              '00000000-0000-0000-0000-000000000001', true),
             ('00000000-0000-0000-0000-0000000000b2', 'Savings', 'savings',
              '00000000-0000-0000-0000-000000000001', true);
         INSERT INTO counterparty (id, name)
             VALUES ('00000000-0000-0000-0000-0000000000c1', 'Store');
         INSERT INTO import_batch (id, kind)
             VALUES ('00000000-0000-0000-0000-0000000000e1', 'manual');
         INSERT INTO transaction (id, date, description, import_batch_id)
             SELECT ('00000000-0000-0000-0000-0000000000d' || n)::uuid, day::date, 'T',
                    '00000000-0000-0000-0000-0000000000e1'
             FROM (VALUES (1, '2026-05-02'), (2, '2026-05-09'), (3, '2026-05-09'),
                          (4, '2026-05-09'), (5, '2026-06-09'), (6, '2026-05-09')) v (n, day);
         -- From the account: t1 3.00, t2 10.00, t4 7 EUR, t5 1.00 beside a 5.00 expense.
         INSERT INTO split (transaction_id, position, from_account_id, from_commodity_id,
                 from_quantity, to_counterparty_id, to_commodity_id, to_quantity)
             SELECT ('00000000-0000-0000-0000-0000000000d' || n)::uuid, 0,
                    '00000000-0000-0000-0000-0000000000b1', m.id, q, c.id, m.id, q
             FROM (VALUES (1, 'USD', 3.00), (2, 'USD', 10.00), (4, 'EUR', 7.00),
                          (5, 'USD', 1.00)) v (n, code, q)
             JOIN commodity m ON m.code = v.code
             JOIN counterparty c ON c.system = 'reconciliation';
         INSERT INTO split (transaction_id, position, from_account_id, from_commodity_id,
                 from_quantity, to_counterparty_id, to_commodity_id, to_quantity,
                 purpose_id, category_id)
             VALUES ('00000000-0000-0000-0000-0000000000d5', 1,
                     '00000000-0000-0000-0000-0000000000b1',
                     '00000000-0000-0000-0000-0000000000a1', 5.00,
                     '00000000-0000-0000-0000-0000000000c1',
                     '00000000-0000-0000-0000-0000000000a1', 5.00,
                     '00000000-0000-0000-0000-000000000001',
                     '00000000-0000-0000-0000-0000000000f1');
         -- To an account: t3 4.00 back to the card, t6 2.50 to the savings.
         INSERT INTO split (transaction_id, position, from_counterparty_id, from_commodity_id,
                 from_quantity, to_account_id, to_commodity_id, to_quantity)
             SELECT ('00000000-0000-0000-0000-0000000000d' || n)::uuid, 0, c.id, m.id, q,
                    a.id, m.id, q
             FROM (VALUES (3, 'Card', 4.00), (6, 'Savings', 2.50)) v (n, account, q)
             JOIN account a ON a.name = v.account
             JOIN commodity m ON m.code = 'USD'
             JOIN counterparty c ON c.system = 'reconciliation';
         INSERT INTO balance_check (id, account_id, commodity_id, date, balance, source)
             VALUES (gen_random_uuid(), '00000000-0000-0000-0000-0000000000b1',
                     '00000000-0000-0000-0000-0000000000a1', '2026-05-02', -3.00, 'ofx');",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Each *Reconciliation* adjustment without a balance check gets one matching
/// the ledger on its day (0035); nothing else changes.
#[sqlx::test(migrations = false)]
async fn orphaned_reconciliations_get_a_check(pool: PgPool) {
    upgrade_to(&pool, 34).await.unwrap();
    orphan_reconciliations(&pool).await;
    let ledger = "SELECT string_agg(s::text, ';' ORDER BY transaction_id, position) FROM split s";
    let before: String = sqlx::query_scalar(ledger).fetch_one(&pool).await.unwrap();

    upgrade_to(&pool, 35).await.unwrap();

    let checks: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT a.name, m.code, b.date::text, b.balance::text, b.source
         FROM balance_check b
         JOIN account a ON a.id = b.account_id
         JOIN commodity m ON m.id = b.commodity_id
         ORDER BY a.name, m.code, b.date",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let expected = [
        ("Card", "EUR", "2026-05-09", "-7.00", "user"),
        ("Card", "USD", "2026-05-02", "-3.00", "ofx"),
        ("Card", "USD", "2026-05-09", "-9.00", "user"),
        ("Card", "USD", "2026-06-09", "-15.00", "user"),
        ("Savings", "USD", "2026-05-09", "2.50", "user"),
    ]
    .map(|(a, m, d, b, s)| (a.into(), m.into(), d.into(), b.into(), s.into()));
    assert_eq!(checks, expected);
    let after: String = sqlx::query_scalar(ledger).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before);
    // Each reads as matching the ledger.
    let rows = store::balance_checks::list(&pool, None, None, None, None, 10)
        .await
        .unwrap();
    assert!(rows.iter().all(|r| r.balance == r.ledger), "{rows:?}");
}

/// A check that comes out different from the ledger stops 0035, naming it,
/// and nothing is changed.
#[sqlx::test(migrations = false)]
async fn a_wrong_check_stops_the_upgrade(pool: PgPool) {
    upgrade_to(&pool, 34).await.unwrap();
    orphan_reconciliations(&pool).await;
    sqlx::raw_sql(
        "CREATE FUNCTION off_by_a_cent() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN NEW.balance := NEW.balance + 0.01; RETURN NEW; END $$;
         CREATE TRIGGER off BEFORE INSERT ON balance_check
             FOR EACH ROW WHEN (NEW.date = '2026-06-09') EXECUTE FUNCTION off_by_a_cent();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let err = upgrade_to(&pool, 35).await.unwrap_err().to_string();
    assert!(
        err.contains("Card on 2026-06-09: -14.99, ledger -15.00"),
        "{err}"
    );
    let checks: i64 = sqlx::query_scalar("SELECT count(*) FROM balance_check")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(checks, 1, "only the one it had");
}
