//! No request, in any test, changes something without an audit log entry
//! that says so: backups follow the audit log. A table counts
//! unless it's listed here.

use sqlx::PgPool;

/// What needs no entry: what the app writes about itself, and sign-ins.
const UNAUDITED: &[&str] = &[
    "_sqlx_migrations",
    "audit_log",
    "deleted_row",
    "undone_op",
    "upgrade",
    "upgrade_migration",
    "upgrade_row",
    "installation",
    "idempotency_key",
    "agent",
    "ai_evaluation",
    "agent_code",
    "agent_secret",
    "api_token",
    "auth_ceremony",
    "device_sign_in",
    "invite",
    "job",
    "learned",
    "staged_asked",
    "token_session",
];

/// Notes, as each transaction commits, the tables it changed without an
/// entry. A fetched price can be fetched again, and a sign-in updates its
/// passkey.
const WATCH: &str = r"
-- Apart: the upgrade tests check every table in `public`.
CREATE SCHEMA watch;
CREATE TABLE watch.unaudited (change text NOT NULL);
CREATE FUNCTION watch.note_unaudited() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    was jsonb := CASE WHEN TG_OP <> 'INSERT' THEN to_jsonb(OLD) END;
    is_ jsonb := CASE WHEN TG_OP <> 'DELETE' THEN to_jsonb(NEW) END;
BEGIN
    IF TG_TABLE_NAME = 'price' AND COALESCE(is_, was)->>'source' <> 'manual' THEN
        RETURN NULL;
    END IF;
    IF TG_TABLE_NAME = 'passkey' THEN
        was := was - '{credential,last_used_at,backup_key}'::text[];
        is_ := is_ - '{credential,last_used_at,backup_key}'::text[];
    END IF;
    IF was IS DISTINCT FROM is_ AND NOT EXISTS (
        SELECT 1 FROM audit_log WHERE xact = txid_current() AND entity <> ALL (TG_ARGV)
    ) THEN
        INSERT INTO watch.unaudited VALUES (TG_OP || ' ' || TG_TABLE_NAME);
    END IF;
    RETURN NULL;
END
$$;";

/// Starts watching, or forgets what the test itself wrote since the last
/// request.
pub async fn watch(pool: &PgPool) {
    let mut tx = pool.begin().await.unwrap();
    // Requests can be sent side by side.
    sqlx::query("SELECT pg_advisory_xact_lock(1)")
        .execute(&mut *tx)
        .await
        .unwrap();
    let watching: bool = sqlx::query_scalar("SELECT to_regclass('watch.unaudited') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    if watching {
        sqlx::query("DELETE FROM watch.unaudited")
            .execute(&mut *tx)
            .await
            .unwrap();
    } else {
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables
             WHERE schemaname = 'public' AND tablename <> ALL ($1)",
        )
        .bind(UNAUDITED)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        let ignored = store::audit::SIGN_INS.map(|e| format!("'{e}'")).join(", ");
        let mut sql = WATCH.to_owned();
        for t in tables {
            sql += &format!(
                "CREATE CONSTRAINT TRIGGER audited AFTER INSERT OR UPDATE OR DELETE ON \"{t}\"
                 DEFERRABLE INITIALLY DEFERRED
                 FOR EACH ROW EXECUTE FUNCTION watch.note_unaudited({ignored});"
            );
        }
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

/// Fails if `request` changed something without an entry.
pub async fn check(pool: &PgPool, request: &str) {
    let missed: Vec<String> = sqlx::query_scalar("SELECT DISTINCT change FROM watch.unaudited")
        .fetch_all(pool)
        .await
        .unwrap();
    assert!(
        missed.is_empty(),
        "{request} has no audit log entry for: {}",
        missed.join(", ")
    );
}
