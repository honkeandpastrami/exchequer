//! `exchequer-backup-manager restore` (design §14.2). To restore, run
//! `deploy/restore`: it stops the server, makes a safety backup, and runs this
//! in a container of its own.

use std::path::Path;

use backup_client::Backup;
use backup_client::versions::Versions;

use crate::dump::Postgres;
use crate::local;

/// The server that will use the restored database.
pub struct Server {
    pub schema: i64,
    pub release: Option<String>,
}

impl Server {
    /// What to say about `backup`; an error if this server can't use it.
    fn takes(&self, backup: &Backup, versions: &Versions) -> Result<String, String> {
        let schema = backup.schema;
        let from = match (&backup.release, versions.range(schema)) {
            (Some(r), Some(range)) if schema < self.schema => {
                format!("from Exchequer {r} (database {schema}, works with {range})")
            }
            (Some(r), _) => format!("from Exchequer {r}"),
            (None, Some(range)) => format!("for Exchequer {range} (database {schema})"),
            (None, None) => format!("for database {schema}"),
        };
        let this = self
            .release
            .as_ref()
            .map(|r| format!(", {r},"))
            .unwrap_or_default();
        if schema == self.schema {
            return Ok(format!(
                "This backup is {from}. It works with this version."
            ));
        }
        if schema < self.schema {
            return Ok(format!(
                "This backup is {from}. This server{this} will upgrade it when it starts."
            ));
        }
        let install = backup.release.as_deref().unwrap_or("a newer version");
        Err(format!(
            "This backup is {from}, newer than this server. This server{this} can't use it. \
             Install {install} first."
        ))
    }
}

/// Restores `file` into the database, which must be empty unless `replace`
/// drops and recreates it. Everything that can be is checked before that.
pub async fn restore(
    postgres: &Postgres,
    file: &Path,
    server: Option<Server>,
    replace: bool,
) -> Result<(), String> {
    let database = std::env::var("PGDATABASE").map_err(|_| "set PGDATABASE")?;
    let path = file.to_str().ok_or("the file's path isn't UTF-8")?;
    if !file.is_file() {
        return Err(format!("{path} not found"));
    }
    let backup = file
        .file_name()
        .and_then(|n| local::named(n.to_str()?))
        .ok_or_else(|| {
            format!(
                "{path} is not named like a backup (exchequer-<time>-v<database>-<version>.dump)"
            )
        })?;
    let schema = backup.schema;
    if let Some(server) = server {
        println!("{}", server.takes(&backup, &Versions::from_env())?);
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

#[cfg(test)]
mod tests;
