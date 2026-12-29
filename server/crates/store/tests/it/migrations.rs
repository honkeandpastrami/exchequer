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
             FROM counterparty WHERE system IS NULL;",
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

fn id(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012}")
}

/// *Opening balances* adjustments: one per account and commodity or more,
/// alone or among other splits.
async fn opening_adjustments(pool: &PgPool) {
    sqlx::raw_sql(
        "INSERT INTO commodity (id, code, kind, precision) VALUES
           ('00000000-0000-0000-0000-000000000001', 'USD', 'fiat', 2),
           ('00000000-0000-0000-0000-000000000002', 'EUR', 'fiat', 2);
         INSERT INTO party (id, name, kind)
           VALUES ('00000000-0000-0000-0000-000000000003', 'Alex', 'person');
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
           ('00000000-0000-0000-0000-000000000004', 'Checking', 'checking',
            '00000000-0000-0000-0000-000000000003', true),
           ('00000000-0000-0000-0000-000000000005', 'Card', 'credit_card',
            '00000000-0000-0000-0000-000000000003', true);
         INSERT INTO import_batch (id, kind)
           VALUES ('00000000-0000-0000-0000-000000000006', 'migration');
         INSERT INTO transaction (id, date, description, import_batch_id)
           SELECT x.id::uuid, x.date::date, x.description, '00000000-0000-0000-0000-000000000006'
           FROM (VALUES
             ('00000000-0000-0000-0000-000000000010', '2026-01-01', 'Opening balance'),
             ('00000000-0000-0000-0000-000000000011', '2026-02-01', 'Opening balance'),
             ('00000000-0000-0000-0000-000000000012', '2026-01-05', 'Several'),
             ('00000000-0000-0000-0000-000000000013', '2026-03-01', 'Opening balance')
           ) x (id, date, description);
         INSERT INTO balance_check (id, account_id, commodity_id, date, balance, source)
           VALUES ('00000000-0000-0000-0000-000000000020', '00000000-0000-0000-0000-000000000004',
                   '00000000-0000-0000-0000-000000000001', '2026-03-01', 90, 'user');",
    )
    .execute(pool)
    .await
    .unwrap();
    let (opening, reconciliation, cash) = ("opening_balances", "reconciliation", "cash");
    // (transaction, position, account, commodity, quantity into it, with)
    for (t, position, account, commodity, quantity, with) in [
        (10, 0, 4, 1, 100, opening),
        (11, 0, 4, 1, 5, opening),
        (13, 0, 4, 1, -8, opening),
        (12, 0, 4, 2, 7, opening),
        (12, 1, 5, 1, -3, cash),
        (12, 2, 5, 1, -40, opening),
        (12, 3, 5, 1, -2, reconciliation),
        (12, 4, 5, 1, -4, cash),
    ] {
        let mut sides = [(Some(id(account)), None), (None, Some(with))];
        if quantity > 0 {
            sides.reverse();
        }
        let [(fa, fc), (ta, tc)] = sides;
        sqlx::query(
            "INSERT INTO split (transaction_id, position, from_account_id, from_counterparty_id,
                 from_commodity_id, from_quantity, to_account_id, to_counterparty_id,
                 to_commodity_id, to_quantity)
             VALUES ($1::uuid, $2::int, $3::uuid,
                     (SELECT id FROM counterparty WHERE system = $4), $5::uuid, $6::int,
                     $7::uuid, (SELECT id FROM counterparty WHERE system = $8), $5::uuid, $6::int)",
        )
        .bind(id(t))
        .bind(position)
        .bind(fa)
        .bind(fc)
        .bind(id(commodity))
        .bind(i32::abs(quantity))
        .bind(ta)
        .bind(tc)
        .execute(pool)
        .await
        .unwrap();
    }
}

/// The earliest *Opening balances* adjustment of each account and commodity
/// becomes its opening balance (0036); any other a reconciliation with a
/// balance check that matches, unless its day has one. Every adjustment is
/// in a transaction of its own, and no balance changes.
#[sqlx::test(migrations = false)]
async fn opening_adjustments_become_opening_balances(pool: PgPool) {
    upgrade_to(&pool, 35).await.unwrap();
    opening_adjustments(&pool).await;
    let all = "SELECT t.date::text, t.description, s.from_account_id::text, s.to_account_id::text,
                      s.from_commodity_id::text, s.from_quantity::text
               FROM split s JOIN transaction t ON t.id = s.transaction_id
               ORDER BY 1, 2, 3, 4, 5, 6";
    type Row = (
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        String,
    );
    let before: Vec<Row> = sqlx::query_as(all).fetch_all(&pool).await.unwrap();

    upgrade_to(&pool, 36).await.unwrap();

    let after: Vec<Row> = sqlx::query_as(all).fetch_all(&pool).await.unwrap();
    assert_eq!(before, after, "same movements, same days");
    let mut db = pool.acquire().await.unwrap();
    let accounts = [id(4), id(5)].map(|a| a.parse().unwrap());
    let show = |rows: Vec<store::opening_balances::OpeningRow>| {
        rows.iter()
            .map(|r| {
                format!(
                    "{} {} {}",
                    r.date,
                    r.quantity,
                    &r.account_id.to_string()[35..]
                )
            })
            .collect::<Vec<_>>()
    };
    let openings = store::opening_balances::of(&mut *db, &accounts)
        .await
        .unwrap();
    assert_eq!(
        show(openings),
        ["2026-01-01 100 4", "2026-01-05 7 4", "2026-01-05 -40 5"]
    );
    let others: Vec<String> = sqlx::query_scalar(
        "SELECT t.id::text FROM transaction t JOIN split s ON s.transaction_id = t.id
         JOIN counterparty c ON c.id IN (s.from_counterparty_id, s.to_counterparty_id)
         WHERE c.system = 'reconciliation' AND t.description = 'Opening balance' ORDER BY t.date",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(others, [id(11), id(13)]);
    let checks: Vec<(String, String)> = sqlx::query_as(
        "SELECT date::text, balance::text FROM balance_check
         WHERE account_id = '00000000-0000-0000-0000-000000000004' AND date >= '2026-02-01'
         ORDER BY date",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        checks,
        [
            ("2026-02-01".into(), "105".into()),
            ("2026-03-01".into(), "90".into())
        ]
    );
    // The splits left behind are numbered from 0 again.
    let left: Vec<(i16, String)> = sqlx::query_as(
        "SELECT position, from_quantity::text FROM split
         WHERE transaction_id = '00000000-0000-0000-0000-000000000012' ORDER BY position",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(left, [(0, "3".into()), (1, "4".into())]);
}

/// Anything 0036 would get wrong stops it, and nothing is changed.
#[sqlx::test(migrations = false)]
async fn a_wrong_opening_balance_stops_the_upgrade(pool: PgPool) {
    upgrade_to(&pool, 35).await.unwrap();
    opening_adjustments(&pool).await;
    let all = "SELECT string_agg(x, ';' ORDER BY x) FROM (
                   SELECT s::text FROM split s UNION ALL SELECT t::text FROM transaction t
                   UNION ALL SELECT b::text FROM balance_check b) y (x)";
    let before: String = sqlx::query_scalar(all).fetch_one(&pool).await.unwrap();
    for (event, wrong, why) in [
        (
            "INSERT ON balance_check",
            "NEW.balance := NEW.balance + 0.01",
            "a new balance check would not match the ledger",
        ),
        (
            "UPDATE ON split",
            "NEW.from_quantity := 6; NEW.to_quantity := 6",
            "a transaction's amount, date or labels would change",
        ),
        (
            "UPDATE ON transaction",
            "NEW.date := NEW.date + 1",
            "a transaction's amount, date or labels would change",
        ),
        (
            "UPDATE ON split",
            // Its adjustment stays as it was.
            "IF NEW.transaction_id = OLD.transaction_id AND NEW.position = OLD.position
                 THEN RETURN OLD; END IF",
            "one would not belong to its account",
        ),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE FUNCTION wrong() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN {wrong}; RETURN NEW; END $$;
             CREATE TRIGGER wrong BEFORE {event} FOR EACH ROW EXECUTE FUNCTION wrong();"
        )))
        .execute(&pool)
        .await
        .unwrap();
        let err = upgrade_to(&pool, 36).await.unwrap_err().to_string();
        assert!(err.contains(why), "{event}: {err}");
        let after: String = sqlx::query_scalar(all).fetch_one(&pool).await.unwrap();
        assert_eq!(after, before, "{event}");
        sqlx::raw_sql("DROP FUNCTION wrong() CASCADE")
            .execute(&pool)
            .await
            .unwrap();
    }
}

/// The rules script goes (0038), its versions kept with the upgrade's
/// record; a past import still says a rule suggested a row's label.
#[sqlx::test(migrations = false)]
async fn rules_go_but_past_imports_name_them(pool: PgPool) {
    upgrade_to(&pool, 37).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO rule_script (version, source) VALUES (1, 'fn a() {}'), (2, 'fn b() {}');
         INSERT INTO suggester (id, kind, name, version, details)
             VALUES ('00000000-0000-0000-0000-0000000000a9', 'rule', 'rules', '2', '{}');",
    )
    .execute(&pool)
    .await
    .unwrap();

    upgrade_to(&pool, 38).await.unwrap();

    let gone: Option<String> = sqlx::query_scalar("SELECT to_regclass('rule_script')::text")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(gone, None);
    let kept: Vec<String> = sqlx::query_scalar(
        "SELECT before->>'source' FROM upgrade_row
         WHERE version = 38 AND table_name = 'rule_script' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(kept, ["fn a() {}", "fn b() {}"]);
    let suggesters: i64 = sqlx::query_scalar("SELECT count(*) FROM suggester WHERE kind = 'rule'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(suggesters, 1);
}

/// The CLI's sign-ins in progress go (0039); a CLI signed in keeps its token,
/// and what came from Firefly keeps its batch and IDs.
#[sqlx::test(migrations = false)]
async fn the_cli_goes_but_not_its_tokens(pool: PgPool) {
    upgrade_to(&pool, 38).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO app_user (id, name) VALUES ('00000000-0000-0000-0000-00000000000a', 'Alex');
         INSERT INTO api_token (id, kind, secret_hash, user_id, expires_at, access)
             VALUES ('00000000-0000-0000-0000-0000000000a1', 'cli', 'x',
                     '00000000-0000-0000-0000-00000000000a', now() + interval '9 days', '{api}');
         INSERT INTO device_sign_in (id, secret_hash, user_code, client, ttl_days, expires_at)
             VALUES (gen_random_uuid(), 'x', 'BCDF-GHJK', 'cli on laptop', 90,
                     now() + interval '5 minutes');
         INSERT INTO import_batch (id, kind)
             VALUES ('00000000-0000-0000-0000-0000000000e1', 'migration');
         INSERT INTO transaction (id, date, description, import_batch_id)
             VALUES ('00000000-0000-0000-0000-0000000000d1', '2026-03-01', 'Shop',
                     '00000000-0000-0000-0000-0000000000e1');
         INSERT INTO transaction_external_ref (transaction_id, source, ref)
             VALUES ('00000000-0000-0000-0000-0000000000d1', 'firefly', '41');",
    )
    .execute(&pool)
    .await
    .unwrap();

    upgrade_to(&pool, 39).await.unwrap();

    let token = store::tokens::find(
        &pool,
        ledger::TokenId::from_uuid("00000000-0000-0000-0000-0000000000a1".parse().unwrap()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(token.kind, store::tokens::Kind::Cli);
    assert!(token.active(time::OffsetDateTime::now_utc()));
    let kept: (String, String) = sqlx::query_as(
        "SELECT b.kind, r.ref FROM transaction t JOIN import_batch b ON b.id = t.import_batch_id
         JOIN transaction_external_ref r ON r.transaction_id = t.id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, ("migration".into(), "41".into()));
}

/// What's staged and what was imported before sets (0042) stay as they were,
/// and a staged row still lets go of what's deleted from the books.
#[sqlx::test(migrations = false)]
async fn staged_imports_become_sets(pool: PgPool) {
    upgrade_to(&pool, 41).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO party (id, name, kind) VALUES
             ('00000000-0000-0000-0000-000000000001', 'Alex', 'person');
         INSERT INTO commodity (id, code, kind, precision) VALUES
             ('00000000-0000-0000-0000-000000000002', 'USD', 'fiat', 2);
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
             ('00000000-0000-0000-0000-000000000003', 'Checking', 'checking',
              '00000000-0000-0000-0000-000000000001', true);
         INSERT INTO category (id, name) VALUES
             ('00000000-0000-0000-0000-000000000004', 'Pets');
         INSERT INTO import_batch (id, kind)
             VALUES ('00000000-0000-0000-0000-000000000006', 'file');
         INSERT INTO transaction (id, date, description, import_batch_id)
             VALUES ('00000000-0000-0000-0000-000000000007', '2026-04-01', 'Shop',
                     '00000000-0000-0000-0000-000000000006');
         INSERT INTO import_fingerprint (account_id, fingerprint, transaction_id)
             VALUES ('00000000-0000-0000-0000-000000000003', 'f1',
                     '00000000-0000-0000-0000-000000000007');
         INSERT INTO imported_row (account_id, fingerprint, file_sha256, raw)
             VALUES ('00000000-0000-0000-0000-000000000003', 'f1', repeat('b', 64), '{}');
         INSERT INTO staged_import (id, file_name, format, file_sha256)
             VALUES ('00000000-0000-0000-0000-000000000005', 'may.csv', 'csv', repeat('c', 64));
         INSERT INTO staged_statement (import_id, position, account_id, commodity_id)
             VALUES ('00000000-0000-0000-0000-000000000005', 0,
                     '00000000-0000-0000-0000-000000000003',
                     '00000000-0000-0000-0000-000000000002');
         INSERT INTO staged_row (import_id, statement, position, date, amount, description,
                                 fingerprint, raw, status, category_id, chosen)
             VALUES ('00000000-0000-0000-0000-000000000005', 0, 0, '2026-05-01', -12, 'VET',
                     'f2', '{}', 'new', '00000000-0000-0000-0000-000000000004',
                     '{category}');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let row = "SELECT to_jsonb(r) FROM staged_row r";
    let before: serde_json::Value = sqlx::query_scalar(row).fetch_one(&pool).await.unwrap();

    upgrade_to(&pool, 42).await.unwrap();

    let after: serde_json::Value = sqlx::query_scalar(row).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before);
    let (title, name): (Option<String>, String) =
        sqlx::query_as("SELECT title, file_name FROM staged_import")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((title, name.as_str()), (None, "may.csv"));
    // It was recorded by no operation there's a record of.
    let xact: Option<i64> = sqlx::query_scalar("SELECT xact FROM imported_row")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(xact, None);

    sqlx::raw_sql("DELETE FROM category")
        .execute(&pool)
        .await
        .unwrap();
    let left: Option<uuid::Uuid> = sqlx::query_scalar("SELECT category_id FROM staged_row")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, None);
}

/// Funders go (0043), recorded; a month keeps its stipends and stays closed,
/// and what's staged for one keeps only its stipends.
#[sqlx::test(migrations = false)]
async fn funders_go_but_not_stipends(pool: PgPool) {
    upgrade_to(&pool, 42).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO party (id, name, kind) VALUES
             ('00000000-0000-0000-0000-000000000001', 'Sam', 'person'),
             ('00000000-0000-0000-0000-000000000002', 'Studio', 'business');
         INSERT INTO settlement (month, id, closed_at)
             VALUES ('2026-03-01', '00000000-0000-0000-0000-000000000003', now());
         INSERT INTO settlement_stipend (month, party_id, amount)
             VALUES ('2026-03-01', '00000000-0000-0000-0000-000000000001', 500);
         INSERT INTO settlement_funder (month, business_id, funder_id)
             VALUES ('2026-03-01', '00000000-0000-0000-0000-000000000002',
                     '00000000-0000-0000-0000-000000000001');
         INSERT INTO staged_import (id, title)
             VALUES ('00000000-0000-0000-0000-000000000005', 'Months');
         INSERT INTO staged_change (import_id, entity, entity_id, position, action, body, base,
                                    before, after)
             VALUES ('00000000-0000-0000-0000-000000000005', 'settlement',
                     '00000000-0000-0000-0000-000000202604', 0, 'update',
                     '{\"stipends\": [1], \"funders\": [2]}', 0,
                     '{\"stipends\": [], \"funders\": []}',
                     '{\"stipends\": [1], \"funders\": [2]}'),
                    ('00000000-0000-0000-0000-000000000005', 'settlement',
                     '00000000-0000-0000-0000-000000202605', 1, 'update',
                     '{\"stipends\": [], \"funders\": [2]}', 0,
                     '{\"stipends\": [], \"funders\": []}',
                     '{\"stipends\": [], \"funders\": [2]}');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let months = "SELECT to_jsonb(s) || to_jsonb(p) FROM settlement s
                  JOIN settlement_stipend p USING (month)";
    let before: serde_json::Value = sqlx::query_scalar(months).fetch_one(&pool).await.unwrap();

    upgrade_to(&pool, 43).await.unwrap();

    let after: serde_json::Value = sqlx::query_scalar(months).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before);
    let staged: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT jsonb_build_array(body, before, after) FROM staged_change")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        staged,
        [serde_json::json!([{ "stipends": [1] }, { "stipends": [] }, { "stipends": [1] }])]
    );
    let dropped: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT before -> 'funder_id' FROM upgrade_row WHERE table_name = 'settlement_funder'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(dropped, ["00000000-0000-0000-0000-000000000001"]);
}

/// Recurring (0044) adds to what's there and changes none of it, and what's
/// staged still can be.
#[sqlx::test(migrations = false)]
async fn recurring_changes_nothing_there_is(pool: PgPool) {
    upgrade_to(&pool, 43).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO party (id, name, kind) VALUES
             ('00000000-0000-0000-0000-000000000001', 'Sam', 'person');
         INSERT INTO commodity (id, code, kind, precision) VALUES
             ('00000000-0000-0000-0000-000000000002', 'USD', 'fiat', 2);
         INSERT INTO account (id, name, kind, owner_id, liquid) VALUES
             ('00000000-0000-0000-0000-000000000003', 'Checking', 'checking',
              '00000000-0000-0000-0000-000000000001', true);
         INSERT INTO import_batch (id, kind)
             VALUES ('00000000-0000-0000-0000-000000000004', 'manual');
         INSERT INTO transaction (id, date, description, import_batch_id)
             VALUES ('00000000-0000-0000-0000-000000000005', '2026-03-01', 'Rent',
                     '00000000-0000-0000-0000-000000000004');
         INSERT INTO split (transaction_id, position, from_account_id, from_commodity_id,
                            from_quantity, to_commodity_id, to_quantity)
             VALUES ('00000000-0000-0000-0000-000000000005', 0,
                     '00000000-0000-0000-0000-000000000003',
                     '00000000-0000-0000-0000-000000000002', 900,
                     '00000000-0000-0000-0000-000000000002', 900);
         INSERT INTO staged_import (id, title)
             VALUES ('00000000-0000-0000-0000-000000000006', 'Tags');
         INSERT INTO staged_change (import_id, entity, entity_id, position, action, body)
             VALUES ('00000000-0000-0000-0000-000000000006', 'tag',
                     '00000000-0000-0000-0000-000000000007', 0, 'create', '{\"name\": \"a\"}');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let there = "SELECT jsonb_build_array(
                     (SELECT jsonb_agg(to_jsonb(s) - 'recurring_id') FROM split s),
                     (SELECT jsonb_agg(to_jsonb(c)) FROM staged_change c))";
    let before: serde_json::Value = sqlx::query_scalar(there).fetch_one(&pool).await.unwrap();

    upgrade_to(&pool, 44).await.unwrap();

    let after: serde_json::Value = sqlx::query_scalar(there).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before);
    let paid: i64 = sqlx::query_scalar("SELECT count(recurring_id) FROM split")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(paid, 0);
}

/// What was recorded before every answer was (0045) stays, as what was shown.
#[sqlx::test(migrations = false)]
async fn recorded_suggestions_were_shown(pool: PgPool) {
    upgrade_to(&pool, 44).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO suggester (id, kind, name, version)
             VALUES ('00000000-0000-0000-0000-000000000001', 'local', 'lexical-knn', '3');
         INSERT INTO suggestion_outcome (id, suggester_id, label, confidence)
             VALUES ('00000000-0000-0000-0000-000000000002',
                     '00000000-0000-0000-0000-000000000001', 'category', 700);",
    )
    .execute(&pool)
    .await
    .unwrap();

    upgrade_to(&pool, 45).await.unwrap();

    let got: (bool, Option<String>) =
        sqlx::query_as("SELECT shown, chosen_by FROM suggestion_outcome")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(got, (true, None));
}
