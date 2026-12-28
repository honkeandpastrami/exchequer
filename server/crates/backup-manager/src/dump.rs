//! Running Postgres's own tools. They take the connection from the standard
//! libpq variables (`PGHOST`, `PGPORT`, `PGUSER`, `PGDATABASE`).

use std::fs::File;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use tokio::process::Command;

/// The password file for libpq, made from the one named by `PGPASSWORD_FILE`
/// (a podman secret): the password is never in the environment or on a
/// command line. `None` without one.
pub fn passfile() -> Result<Option<PathBuf>, String> {
    if std::env::var_os("PGPASSWORD").is_some_and(|p| !p.is_empty()) {
        return Err("PGPASSWORD is set; use PGPASSWORD_FILE".to_owned());
    }
    let Some(secret) = std::env::var_os("PGPASSWORD_FILE").filter(|f| !f.is_empty()) else {
        return Ok(None);
    };
    let secret = PathBuf::from(secret);
    let password = std::fs::read_to_string(&secret)
        .map_err(|e| format!("can't read PGPASSWORD_FILE ({}): {e}", secret.display()))?;
    let password = password.trim_end_matches('\n');
    let path = std::env::temp_dir().join(format!("exchequer-pgpass-{}", std::process::id()));
    // From an earlier run of the container, perhaps.
    let _ = std::fs::remove_file(&path);
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut f| writeln!(f, "*:*:*:*:{}", escaped(password)))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(Some(path))
}

/// A password file's format escapes `:` and `\`.
fn escaped(password: &str) -> String {
    password.replace('\\', "\\\\").replace(':', "\\:")
}

#[derive(Clone)]
pub struct Postgres {
    pub passfile: Option<PathBuf>,
}

impl Postgres {
    /// The newest migration applied to the database.
    pub async fn schema(&self) -> Result<i64, String> {
        let out = self
            .query("SELECT coalesce(max(version), 0) FROM _sqlx_migrations WHERE success")
            .await?;
        match out.trim().parse() {
            Ok(0) => Err("the database has no migrations applied".to_owned()),
            Ok(n) => Ok(n),
            Err(_) => Err(format!("unexpected schema version {out:?}")),
        }
    }

    /// The release that last ran on the database; `None` if none said so.
    pub async fn release(&self) -> Result<Option<String>, String> {
        // Its own query: one that names a missing table fails.
        let there = self
            .query("SELECT to_regclass('public.installation') IS NOT NULL")
            .await?;
        if there.trim() != "t" {
            return Ok(None);
        }
        let ran = self
            .query("SELECT coalesce(ran, '') FROM installation")
            .await?;
        Ok(Some(ran.trim().to_owned()).filter(|r| !r.is_empty()))
    }

    /// The passkeys' keys, which copies in the cloud are encrypted to; none in a
    /// database from before there were any.
    pub async fn backup_keys(&self) -> Result<Vec<String>, String> {
        let there = self
            .query(
                "SELECT count(*) FROM pg_attribute
                 WHERE attrelid = to_regclass('public.passkey') AND attname = 'backup_key'",
            )
            .await?;
        if there.trim() != "1" {
            return Ok(Vec::new());
        }
        let keys = self
            .query(
                "SELECT DISTINCT p.backup_key FROM passkey p JOIN app_user u ON u.id = p.user_id
                 WHERE u.removed_at IS NULL AND p.backup_key IS NOT NULL",
            )
            .await?;
        Ok(keys.split_whitespace().map(str::to_owned).collect())
    }

    /// Dumps the database into `file`, and checks that the dump can be read.
    pub async fn dump(&self, file: &Path) -> Result<(), String> {
        let file = file.to_str().ok_or("the backup directory isn't UTF-8")?;
        self.run(
            "pg_dump",
            &[
                "--no-password",
                "--format=custom",
                "--lock-wait-timeout=60s",
                &format!("--file={file}"),
            ],
        )
        .await?;
        self.readable(file).await
    }

    /// Checks that `file` is a dump.
    pub async fn readable(&self, file: &str) -> Result<(), String> {
        self.run("pg_restore", &["--list", file]).await.map(drop)
    }

    /// Drops the database, if it's there, and creates it again. Refused while
    /// anything (the server) is connected to it.
    pub async fn recreate(&self, database: &str) -> Result<(), String> {
        let maintenance = "--maintenance-db=postgres";
        self.run("dropdb", &["--if-exists", maintenance, "--", database])
            .await?;
        self.run("createdb", &[maintenance, "--", database])
            .await
            .map(drop)
    }

    pub async fn is_empty(&self) -> Result<bool, String> {
        let tables = self
            .query("SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")
            .await?;
        Ok(tables.trim() == "0")
    }

    /// Restores all of `file` or nothing; the connected user owns the result.
    pub async fn restore(&self, database: &str, file: &str) -> Result<(), String> {
        self.run(
            "pg_restore",
            &[
                "--exit-on-error",
                "--single-transaction",
                "--no-owner",
                "--no-acl",
                &format!("--dbname={database}"),
                file,
            ],
        )
        .await
        .map(drop)
    }

    async fn query(&self, sql: &str) -> Result<String, String> {
        self.run("psql", &["-XAtq", "-v", "ON_ERROR_STOP=1", "-c", sql])
            .await
    }

    async fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new(program);
        command.args(args).env("LC_ALL", "C").kill_on_drop(true);
        if let Some(p) = &self.passfile {
            command.env("PGPASSFILE", p);
        }
        let out = command
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .map_err(|e| format!("can't run {program}: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let said: String = stderr.trim().chars().take(1000).collect();
        Err(if said.is_empty() {
            format!("{program}: {}", out.status)
        } else {
            said
        })
    }
}

#[cfg(test)]
mod tests;
