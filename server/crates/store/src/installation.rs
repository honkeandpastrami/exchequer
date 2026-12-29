//! What the server knows about this database besides the ledger: the release
//! that last ran on it, and an upgrade that failed. Its one-row table is no
//! migration's: it must be there before they run, and stay when they fail.
//! Releases that don't know it ignore it.

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Installation {
    /// The release that last ran on this database.
    pub ran: Option<String>,
    /// The first release that works with it as it is.
    pub needs: Option<String>,
    /// The last upgrade that didn't succeed.
    pub tried: Option<Tried>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tried {
    /// To this release.
    pub release: String,
    pub at: OffsetDateTime,
    /// The backup made before it.
    pub backup: Option<String>,
    /// Why it failed, for the caller to read; `None` if it was cut short.
    pub failure: Option<String>,
    /// How many times in a row it was cut short.
    pub cut_short: i32,
}

/// Reads it; a database without the table is a new one.
pub async fn read(pool: &PgPool) -> Result<Installation, sqlx::Error> {
    let mut db = pool.acquire().await?;
    let there: bool = sqlx::query_scalar("SELECT to_regclass('public.installation') IS NOT NULL")
        .fetch_one(&mut *db)
        .await?;
    if !there {
        return Ok(Installation::default());
    }
    type Row = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<OffsetDateTime>,
        Option<String>,
        Option<String>,
        i32,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT ran, needs, tried, tried_at, tried_backup, failure, cut_short FROM installation",
    )
    .fetch_optional(&mut *db)
    .await?;
    let Some((ran, needs, tried, at, backup, failure, cut_short)) = row else {
        return Ok(Installation::default());
    };
    let tried = tried.zip(at).map(|(release, at)| Tried {
        release,
        at,
        backup,
        failure,
        cut_short,
    });
    Ok(Installation { ran, needs, tried })
}

/// `release` runs on this database, upgraded if it had to be; `needs` is the
/// first that can. Another
/// release's failed upgrade stays known.
pub async fn runs(pool: &PgPool, release: &str, needs: &str) -> Result<(), sqlx::Error> {
    let mut db = row(pool).await?;
    sqlx::query(
        "UPDATE installation SET tried = NULL, tried_at = NULL, tried_backup = NULL,
                                 failure = NULL, cut_short = 0 WHERE tried = $1",
    )
    .bind(release)
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE installation SET ran = $1, needs = $2")
        .bind(release)
        .bind(needs)
        .execute(&mut *db)
        .await?;
    Ok(())
}

/// When `release` first asked for the backup its upgrade needs, unless another
/// has asked since.
pub async fn asked(pool: &PgPool, release: &str) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    let mut db = row(pool).await?;
    sqlx::query_scalar("SELECT asked_at FROM installation WHERE asked = $1")
        .bind(release)
        .fetch_optional(&mut *db)
        .await
}

/// `release` asks for that backup now: when that is.
pub async fn asking(pool: &PgPool, release: &str) -> Result<OffsetDateTime, sqlx::Error> {
    let mut db = row(pool).await?;
    sqlx::query_scalar(
        "UPDATE installation SET asked = $1, asked_at = clock_timestamp() RETURNING asked_at",
    )
    .bind(release)
    .fetch_one(&mut *db)
    .await
}

/// The upgrade to `release` starts. Until [`runs`] or [`failed`], it counts
/// as cut short.
pub async fn trying(pool: &PgPool, release: &str, backup: Option<&str>) -> Result<(), sqlx::Error> {
    let mut db = row(pool).await?;
    sqlx::query(
        "UPDATE installation SET
             cut_short = CASE WHEN tried = $1 AND failure IS NULL THEN cut_short + 1 ELSE 1 END,
             tried = $1, tried_at = clock_timestamp(), tried_backup = $2, failure = NULL",
    )
    .bind(release)
    .bind(backup)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// The upgrade to `release` failed. Without a `backup`, one it made before
/// stays known.
pub async fn failed(
    pool: &PgPool,
    release: &str,
    backup: Option<&str>,
    failure: &str,
) -> Result<(), sqlx::Error> {
    let mut db = row(pool).await?;
    sqlx::query(
        "UPDATE installation SET
             tried_backup = COALESCE($2, CASE WHEN tried = $1 THEN tried_backup END),
             tried = $1, tried_at = clock_timestamp(), failure = $3, cut_short = 0",
    )
    .bind(release)
    .bind(backup)
    .bind(failure)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// Makes sure the table, its row and its newer columns are there.
async fn row(pool: &PgPool) -> Result<sqlx::pool::PoolConnection<sqlx::Postgres>, sqlx::Error> {
    let mut db = pool.acquire().await?;
    let there: bool = sqlx::query_scalar("SELECT to_regclass('public.installation') IS NOT NULL")
        .fetch_one(&mut *db)
        .await?;
    if !there {
        create(&mut db).await?;
    }
    // Looked for first: altering the table waits for a dump to finish.
    let asked: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_attribute
                        WHERE attrelid = 'public.installation'::regclass AND attname = 'asked_at')",
    )
    .fetch_one(&mut *db)
    .await?;
    if !asked {
        sqlx::query(
            "ALTER TABLE installation ADD COLUMN asked text, ADD COLUMN asked_at timestamptz",
        )
        .execute(&mut *db)
        .await?;
    }
    Ok(db)
}

async fn create(db: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::raw_sql(
        "CREATE TABLE installation (
             one          boolean PRIMARY KEY DEFAULT true CHECK (one),
             ran          text,
             needs        text,
             tried        text,
             tried_at     timestamptz,
             tried_backup text,
             failure      text,
             cut_short    integer NOT NULL DEFAULT 0
         );
         INSERT INTO installation DEFAULT VALUES;",
    )
    .execute(db)
    .await?;
    Ok(())
}
