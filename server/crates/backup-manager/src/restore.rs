//! `exchequer-backup-manager restore` (design §14.2). To restore, run
//! `deploy/restore`: it stops the server, makes a safety backup, and runs this
//! in a container of its own.

use std::path::Path;

use crate::dump::Postgres;
use crate::local;

/// Restores `file` into the database, which must be empty unless `replace`
/// drops and recreates it. Everything that can be is checked before that.
pub async fn restore(
    postgres: &Postgres,
    file: &Path,
    server_schema: Option<i64>,
    replace: bool,
) -> Result<(), String> {
    let database = std::env::var("PGDATABASE").map_err(|_| "set PGDATABASE")?;
    let path = file.to_str().ok_or("the file's path isn't UTF-8")?;
    if !file.is_file() {
        return Err(format!("{path} not found"));
    }
    let schema = file
        .file_name()
        .and_then(|n| local::schema(n.to_str()?))
        .ok_or_else(|| {
            format!("{path} is not named like a backup (exchequer-<time>-v<schema>.dump)")
        })?;
    // An older one is fine: the server migrates it when it starts.
    if let Some(max) = server_schema
        && schema > max
    {
        return Err(format!(
            "the dump has schema v{schema}, newer than this server's v{max}: \
             restore with a newer server"
        ));
    }
    postgres.readable(path).await?;
    if replace {
        postgres.recreate(&database).await?;
        println!("replaced {database} with an empty database");
    }
    if !postgres.is_empty().await? {
        return Err(format!("{database} is not empty: use --replace"));
    }
    postgres.restore(&database, path).await?;
    let restored = postgres.schema().await?;
    if restored != schema {
        return Err(format!(
            "restored, but the data has schema v{restored} while the name says v{schema}"
        ));
    }
    println!("restored {path} (schema v{schema}) into {database}");
    Ok(())
}
