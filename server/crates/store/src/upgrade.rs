//! Runs the pending migrations on a live database (design §14.3): all of
//! them in one transaction, each recorded row by row and checked before
//! anything is saved. Any failure leaves the database as it was.
//!
//! What a migration may change it declares in its SQL, with the functions of
//! migration 0034. The queries around a migration aren't checked at compile
//! time: they run against whatever schema the migration before left.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sqlx::migrate::{MigrateError, Migrator};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgExecutor, PgPool};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

/// The migration that creates the record: it and those before aren't
/// recorded themselves.
const RECORDED_AFTER: i64 = 34;

/// Tables the server itself writes.
const OWN: [&str; 5] = [
    "_sqlx_migrations",
    "installation",
    "upgrade",
    "upgrade_migration",
    "upgrade_row",
];

/// One upgrade at a time, for the length of its transaction.
const LOCK: i64 = 0x6578_6368_7570;

#[derive(Debug)]
pub enum Error {
    Db(sqlx::Error),
    /// This migration's SQL failed, or the database isn't one this server
    /// can upgrade.
    Migrate(MigrateError),
    /// Applied migrations this server doesn't have: a newer one ran here.
    Newer(i64),
    /// A migration did something it may not.
    Refused {
        version: i64,
        why: String,
    },
}

impl std::error::Error for Error {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => e.fmt(f),
            Self::Migrate(e) => e.fmt(f),
            Self::Newer(v) => write!(
                f,
                "the database has migration {v}, which this server doesn't know: run a newer one"
            ),
            Self::Refused { version, why } => write!(f, "migration {version} {why}"),
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

impl From<MigrateError> for Error {
    fn from(e: MigrateError) -> Self {
        Self::Migrate(e)
    }
}

/// What a start has to do.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// The newest migration applied; `None` for an empty database.
    pub applied: Option<i64>,
    pub pending: Vec<i64>,
}

/// Which migrations are pending. Fails, before anything is touched, on a
/// database this server can't upgrade: newer than it, or migrated by code
/// that has changed since.
pub async fn plan(db: &mut PgConnection, migrator: &Migrator) -> Result<Plan, Error> {
    let applied: Vec<(i64, Vec<u8>, bool)> = if exists(db, "_sqlx_migrations").await? {
        sqlx::query_as("SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *db)
            .await?
    } else {
        vec![]
    };
    for (version, checksum, success) in &applied {
        let known = migrator
            .iter()
            .find(|m| m.version == *version)
            .ok_or(Error::Newer(*version))?;
        if !success {
            return Err(MigrateError::Dirty(*version).into());
        }
        if known.checksum.as_ref() != checksum.as_slice() {
            return Err(MigrateError::VersionMismatch(*version).into());
        }
    }
    Ok(Plan {
        applied: applied.last().map(|(v, ..)| *v),
        pending: migrator
            .iter()
            .map(|m| m.version)
            .filter(|v| applied.iter().all(|(a, ..)| a != v))
            .collect(),
    })
}

/// Runs what's pending, all or nothing, and records it as an upgrade to
/// `release`, after the backup `backup`. A failure is recorded too.
pub async fn run(
    pool: &PgPool,
    migrator: &Migrator,
    release: &str,
    backup: Option<&str>,
) -> Result<Plan, Error> {
    // Its own connection, closed after: a failed migration leaves sqlx's
    // session lock behind.
    let mut db = pool.acquire().await?.detach();
    let done = run_all(&mut db, migrator, release, backup).await;
    let _ = db.close().await;
    if let Err(e) = &done {
        // If this fails too, the caller still gets what went wrong first.
        let _ = record_failure(pool, release, backup, &e.to_string()).await;
    }
    done
}

async fn run_all(
    db: &mut PgConnection,
    migrator: &Migrator,
    release: &str,
    backup: Option<&str>,
) -> Result<Plan, Error> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(&mut *tx)
        .await?;
    let plan = plan(&mut tx, migrator).await?;
    let Some(&last) = plan.pending.last() else {
        return Ok(plan);
    };
    if plan.applied.is_none() {
        // Nothing here to change, or to compare with.
        migrator.run_direct(Some(last), &mut *tx, false).await?;
        tx.commit().await?;
        return Ok(plan);
    }

    let mut upgrade: Option<i64> = None;
    let mut before = None;
    for m in migrator
        .iter()
        .filter(|m| plan.pending.contains(&m.version))
    {
        if m.no_tx {
            return Err(refused(m.version, "opts out of the transaction"));
        }
        let recorded = m.version > RECORDED_AFTER;
        if recorded {
            let id = match upgrade {
                Some(id) => id,
                None => *upgrade.insert(start(&mut tx, release, backup).await?),
            };
            note(&mut tx, id, m.version, &m.description).await?;
            let b = match before.take() {
                Some(b) => b,
                None => Before::take(&mut tx).await?,
            };
            watch(&mut tx, m.version, &b).await?;
            before = Some(b);
        }
        migrator
            .run_direct(Some(m.version), &mut *tx, false)
            .await?;
        if let (true, Some(b)) = (recorded, before.take()) {
            before = Some(check(&mut tx, m.version, b).await?);
        }
    }
    // Those that ran before there was a record are listed, no more.
    if plan.pending.contains(&RECORDED_AFTER) {
        let id = match upgrade {
            Some(id) => id,
            None => start(&mut tx, release, backup).await?,
        };
        for m in migrator
            .iter()
            .filter(|m| m.version <= RECORDED_AFTER && plan.pending.contains(&m.version))
        {
            note(&mut tx, id, m.version, &m.description).await?;
        }
    }
    tx.commit().await?;
    Ok(plan)
}

/// Records a failed upgrade, once however often it fails the same way. Does
/// nothing on a database without the record.
pub async fn record_failure(
    pool: &PgPool,
    release: &str,
    backup: Option<&str>,
    error: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    if !exists(&mut tx, "upgrade").await? {
        return Ok(());
    }
    let again = sqlx::query(
        "UPDATE upgrade SET at = now(), attempts = attempts + 1, backup = COALESCE($2, backup)
         WHERE id = (SELECT max(id) FROM upgrade) AND failed AND release = $1 AND error = $3",
    )
    .bind(release)
    .bind(backup)
    .bind(error)
    .execute(&mut *tx)
    .await?;
    if again.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO upgrade (release, backup, failed, error) VALUES ($1, $2, true, $3)",
        )
        .bind(release)
        .bind(backup)
        .bind(error)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

fn refused(version: i64, why: impl Into<String>) -> Error {
    Error::Refused {
        version,
        why: why.into(),
    }
}

async fn exists(db: &mut PgConnection, table: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT to_regclass('public.' || $1) IS NOT NULL")
        .bind(table)
        .fetch_one(db)
        .await
}

async fn start(
    db: &mut PgConnection,
    release: &str,
    backup: Option<&str>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("INSERT INTO upgrade (release, backup) VALUES ($1, $2) RETURNING id")
        .bind(release)
        .bind(backup)
        .fetch_one(db)
        .await
}

async fn note(
    db: &mut PgConnection,
    upgrade: i64,
    version: i64,
    description: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO upgrade_migration (version, upgrade_id, description) VALUES ($1, $2, $3)",
    )
    .bind(version)
    .bind(upgrade)
    .bind(description)
    .execute(db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------- The record ----

/// An upgrade, or a failed try.
#[derive(Debug)]
pub struct Upgrade {
    pub id: i64,
    pub at: OffsetDateTime,
    pub release: String,
    pub backup: Option<String>,
    pub failed: bool,
    /// `None` also once it's erased.
    pub error: Option<String>,
    pub attempts: i32,
    /// Whether the rows it changed are still kept.
    pub has_rows: bool,
}

/// A migration an upgrade ran.
#[derive(Debug)]
pub struct Ran {
    pub upgrade_id: i64,
    pub version: i64,
    pub description: String,
    /// `{"split": {"add": 1}}`; `None` if it wasn't recorded.
    pub counts: Option<Value>,
}

/// A row a migration changed. Its numbers are text.
#[derive(Debug)]
pub struct ChangedRow {
    pub id: i64,
    pub version: i64,
    pub table_name: String,
    pub action: String,
    pub key: Value,
    pub before: Option<Value>,
    pub after: Option<Value>,
    /// The transaction it is or belongs to, as it is now.
    pub transaction_id: Option<Uuid>,
    pub date: Option<Date>,
    pub description: Option<String>,
}

/// Every upgrade, newest first.
pub async fn upgrades(db: impl PgExecutor<'_>) -> Result<Vec<Upgrade>, sqlx::Error> {
    sqlx::query_as!(
        Upgrade,
        r#"SELECT u.id, u.at, u.release, u.backup, u.failed, u.error, u.attempts,
                  EXISTS (SELECT 1 FROM upgrade_row r JOIN upgrade_migration m USING (version)
                          WHERE m.upgrade_id = u.id) AS "has_rows!"
           FROM upgrade u ORDER BY u.id DESC"#
    )
    .fetch_all(db)
    .await
}

/// Every migration run by an upgrade, in order.
pub async fn migrations(db: impl PgExecutor<'_>) -> Result<Vec<Ran>, sqlx::Error> {
    sqlx::query_as!(
        Ran,
        "SELECT upgrade_id, version, description, counts FROM upgrade_migration ORDER BY version"
    )
    .fetch_all(db)
    .await
}

/// The rows an upgrade changed, in order, from after row `after`.
pub async fn changed_rows(
    db: impl PgExecutor<'_>,
    upgrade: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<ChangedRow>, sqlx::Error> {
    sqlx::query_as!(
        ChangedRow,
        r#"SELECT r.id, r.version, r.table_name, r.action,
                  COALESCE(exact(r.key), '{}') AS "key!", exact(r.before) AS before,
                  exact(r.after) AS after,
                  t.id AS "transaction_id?", t.date AS "date?", t.description AS "description?"
           FROM upgrade_row r
           JOIN upgrade_migration m USING (version)
           LEFT JOIN transaction t ON t.id = (CASE
               WHEN r.table_name = 'transaction' THEN r.key ->> 'id'
               ELSE COALESCE(r.after ->> 'transaction_id', r.key ->> 'transaction_id',
                             r.before ->> 'transaction_id') END)::uuid
           WHERE m.upgrade_id = $1 AND r.id > $2
           ORDER BY r.id LIMIT $3"#,
        upgrade,
        after,
        limit
    )
    .fetch_all(db)
    .await
}

// ---------------------------------------------------- Before and after ----

/// Every table's columns and their types.
type Columns = BTreeMap<String, BTreeMap<String, String>>;

/// What a migration is compared with. The balances and balance checks are in
/// the temporary tables `upgrade_balances` and `upgrade_balance_checks`.
struct Before {
    columns: Columns,
}

impl Before {
    async fn take(db: &mut PgConnection) -> Result<Self, sqlx::Error> {
        sqlx::raw_sql(
            "DROP TABLE IF EXISTS pg_temp.upgrade_balances, pg_temp.upgrade_balance_checks;
             CREATE TEMP TABLE upgrade_balances ON COMMIT DROP AS
                 SELECT * FROM checked_balances;
             CREATE TEMP TABLE upgrade_balance_checks ON COMMIT DROP AS
                 SELECT * FROM checked_balance_checks;",
        )
        .execute(&mut *db)
        .await?;
        Ok(Self {
            columns: columns(db).await?,
        })
    }
}

async fn columns(db: &mut PgConnection) -> Result<Columns, sqlx::Error> {
    let all: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod)
         FROM pg_class c
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
           AND c.relname <> ALL ($1)",
    )
    .bind(OWN.as_slice())
    .fetch_all(db)
    .await?;
    let mut tables = Columns::new();
    for (table, column, kind) in all {
        tables.entry(table).or_default().insert(column, kind);
    }
    Ok(tables)
}

/// Records every row changed from here on as migration `version`'s.
async fn watch(db: &mut PgConnection, version: i64, before: &Before) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('exchequer.migration', $1, true)")
        .bind(version.to_string())
        .execute(&mut *db)
        .await?;
    for table in before.columns.keys() {
        // ALWAYS: also with session_replication_role = replica.
        let sql: String = sqlx::query_scalar(
            "SELECT format(
                'CREATE TRIGGER migration_record AFTER INSERT OR UPDATE OR DELETE ON %1$I
                     FOR EACH ROW EXECUTE FUNCTION record_migrated_row(%2$s);
                 CREATE TRIGGER migration_truncate BEFORE TRUNCATE ON %1$I
                     FOR EACH STATEMENT EXECUTE FUNCTION record_migrated_row();
                 ALTER TABLE %1$I ENABLE ALWAYS TRIGGER migration_record;
                 ALTER TABLE %1$I ENABLE ALWAYS TRIGGER migration_truncate;',
                $1, (SELECT string_agg(quote_literal(c), ', ')
                     FROM unnest(primary_key(quote_ident($1)::regclass)) c))",
        )
        .bind(table)
        .fetch_one(&mut *db)
        .await?;
        sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut *db).await?;
    }
    Ok(())
}

/// Checks what migration `version` did against what it declared and against
/// `before`, sums it up, and returns what to compare the next one with.
async fn check(db: &mut PgConnection, version: i64, before: Before) -> Result<Before, Error> {
    // Anything still deferred happens now, while it's recorded.
    sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
        .execute(&mut *db)
        .await?;
    let declared: Value =
        sqlx::query_scalar("SELECT declared FROM upgrade_migration WHERE version = $1")
            .bind(version)
            .fetch_one(&mut *db)
            .await?;
    let declared = Declared::read(&declared);

    let after = columns(db).await?;
    let new = unwatch(db, version, &before.columns, &after, &declared).await?;
    record_new(db, version, &new).await?;
    let mut problems = declared.lost(&before.columns, &after);
    problems.extend(undeclared_rows(db, version, &new, &declared).await?);
    if !problems.is_empty() {
        return Err(refused(
            version,
            format!("changes more than it declares: {}", problems.join("; ")),
        ));
    }
    if !declared.expects.contains("balances") {
        let wrong: Option<String> = sqlx::query_scalar(
            "SELECT string_agg(d.what, '; ')
             FROM (SELECT format('%s on %s, by %s', COALESCE(n.account, o.account), date,
                                 COALESCE(n.change, 0) - COALESCE(o.change, 0)) AS what
                   FROM upgrade_balances o
                   FULL JOIN checked_balances n USING (account_id, commodity_id, date)
                   WHERE o.change IS DISTINCT FROM n.change
                   ORDER BY date LIMIT 5) d",
        )
        .fetch_one(&mut *db)
        .await?;
        if let Some(w) = wrong {
            return Err(refused(version, format!("would change balances: {w}")));
        }
    }
    if !declared.expects.contains("balance_checks") {
        let wrong: Option<String> = sqlx::query_scalar(
            "SELECT string_agg(d.what, '; ')
             FROM (SELECT format('%s on %s', o.account, o.date) AS what
                   FROM upgrade_balance_checks o
                   LEFT JOIN checked_balance_checks n ON n.id = o.id
                   WHERE (o.account_id, o.commodity_id, o.date, o.balance)
                         IS DISTINCT FROM (n.account_id, n.commodity_id, n.date, n.balance)
                   ORDER BY o.date LIMIT 5) d",
        )
        .fetch_one(&mut *db)
        .await?;
        if let Some(w) = wrong {
            return Err(refused(
                version,
                format!("would change balance checks: {w}"),
            ));
        }
    }

    sqlx::query(
        "UPDATE upgrade_migration SET counts = (
             SELECT COALESCE(jsonb_object_agg(table_name, actions), '{}')
             FROM (SELECT table_name, jsonb_object_agg(action, n) AS actions
                   FROM (SELECT table_name, action, count(*) AS n FROM upgrade_row
                         WHERE version = $1 GROUP BY 1, 2) a
                   GROUP BY 1) t)
         WHERE version = $1",
    )
    .bind(version)
    .execute(&mut *db)
    .await?;
    if declared.expects.is_empty() {
        Ok(Before { columns: after })
    } else {
        Ok(Before::take(db).await?)
    }
}

/// Stops recording. Fails if the migration got rid of a trigger, so that
/// something may not have been recorded. Returns the tables it created.
async fn unwatch(
    db: &mut PgConnection,
    version: i64,
    before: &Columns,
    after: &Columns,
    declared: &Declared,
) -> Result<BTreeSet<String>, Error> {
    sqlx::query("SELECT set_config('exchequer.migration', '', true)")
        .execute(&mut *db)
        .await?;
    let watched: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid
         WHERE t.tgname IN ('migration_record', 'migration_truncate') AND t.tgenabled = 'A'
         GROUP BY 1 HAVING count(*) = 2",
    )
    .fetch_all(&mut *db)
    .await?;
    let mut new = BTreeSet::new();
    for table in after.keys() {
        if watched.contains(table) {
            sqlx::raw_sql(AssertSqlSafe(format!(
                r#"DROP TRIGGER migration_record ON "{0}";
                   DROP TRIGGER migration_truncate ON "{0}""#,
                table.replace('"', "\"\"")
            )))
            .execute(&mut *db)
            .await?;
        } else if !before.contains_key(table) || declared.drops(table, None) {
            new.insert(table.clone());
        } else {
            return Err(refused(
                version,
                format!("removed what records changes to {table}"),
            ));
        }
    }
    Ok(new)
}

/// Records every row of the tables it created: they had no triggers.
async fn record_new(
    db: &mut PgConnection,
    version: i64,
    new: &BTreeSet<String>,
) -> Result<(), sqlx::Error> {
    for table in new {
        let sql = format!(
            r#"INSERT INTO upgrade_row (version, table_name, action, key, after)
               SELECT $1, $2, 'add', pick(to_jsonb(t), primary_key(quote_ident($2)::regclass)),
                      to_jsonb(t)
               FROM "{}" t"#,
            table.replace('"', "\"\"")
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(version)
            .bind(table)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

// ----------------------------------------------------- What it declared ----

#[derive(Default)]
struct Declared {
    columns: BTreeSet<(String, String)>,
    adds: BTreeSet<String>,
    deletes: BTreeSet<String>,
    dropped: BTreeSet<(String, Option<String>)>,
    expects: BTreeSet<String>,
}

impl Declared {
    fn read(calls: &Value) -> Self {
        let mut d = Self::default();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        for c in calls.as_array().into_iter().flatten() {
            let table = text(&c["table"]);
            match c["does"].as_str() {
                Some("changes") => {
                    for column in c["columns"].as_array().into_iter().flatten() {
                        d.columns.insert((table.clone(), text(column)));
                    }
                    if c["adds"] == true {
                        d.adds.insert(table.clone());
                    }
                    if c["deletes"] == true {
                        d.deletes.insert(table);
                    }
                }
                Some("drops") => {
                    d.dropped
                        .insert((table, c["column"].as_str().map(str::to_owned)));
                }
                Some("expects") => {
                    d.expects.insert(text(&c["check"]));
                }
                _ => {}
            }
        }
        d
    }

    /// Whether it drops this table, or this column of it.
    fn drops(&self, table: &str, column: Option<&str>) -> bool {
        self.dropped
            .iter()
            .any(|(t, c)| t == table && (c.is_none() || c.as_deref() == column))
    }

    /// Columns that are gone, or of another type, without having been
    /// recorded.
    fn lost(&self, before: &Columns, after: &Columns) -> Vec<String> {
        let mut lost = vec![];
        for (table, columns) in before {
            let Some(now) = after.get(table) else {
                if !self.drops(table, None) {
                    lost.push(format!("drops {table}"));
                }
                continue;
            };
            for (column, kind) in columns {
                if now.get(column) != Some(kind) && !self.drops(table, Some(column)) {
                    lost.push(format!("drops or retypes {table}.{column}"));
                }
            }
        }
        lost
    }
}

/// Recorded changes it didn't declare.
async fn undeclared_rows(
    db: &mut PgConnection,
    version: i64,
    new: &BTreeSet<String>,
    declared: &Declared,
) -> Result<Vec<String>, sqlx::Error> {
    let did: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT r.table_name, r.action, c.name, count(*)
         FROM upgrade_row r
         LEFT JOIN LATERAL jsonb_object_keys(r.after) c(name) ON r.action = 'change'
         WHERE r.version = $1 AND r.action <> 'drop'
         GROUP BY 1, 2, 3 ORDER BY 1, 2, 3",
    )
    .bind(version)
    .fetch_all(db)
    .await?;
    Ok(did
        .into_iter()
        .filter(|(table, action, column, _)| {
            let ok = match (action.as_str(), column) {
                ("add", _) => declared.adds.contains(table) || new.contains(table),
                ("delete", _) => declared.deletes.contains(table),
                (_, Some(c)) => declared.columns.contains(&(table.clone(), c.clone())),
                _ => false,
            };
            !ok
        })
        .map(
            |(table, action, column, n)| match (action.as_str(), column) {
                ("add", _) => format!("adds {n} to {table}"),
                ("delete", _) => format!("deletes {n} from {table}"),
                (_, c) => format!("changes {table}.{} in {n}", c.unwrap_or_default()),
            },
        )
        .collect())
}
