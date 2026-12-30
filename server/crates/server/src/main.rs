//! `exchequer-server`: runs the API, prints its OpenAPI document, release or
//! schema version, checks a running server's health, or invites someone.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use backup_client::versions::Versions;
use clap::{Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

mod config;
mod gate;
mod upgrade;

use config::Config;
use gate::Gate;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the API server (the default).
    Serve,
    /// Print the OpenAPI document as JSON.
    Openapi,
    /// Print the MCP tools as JSON.
    Mcp,
    /// Print the newest schema migration this binary knows. A restore checks a
    /// dump against it (deploy/restore).
    SchemaVersion,
    /// Print this release, such as `4.0.0`.
    Release,
    /// Print the web app's address, `EXCHEQUER_ORIGIN`.
    Origin,
    /// Exit 0 if the server at `EXCHEQUER_BIND` answers `/healthz` with 200;
    /// 1 otherwise. The container's health
    /// check: the image has no shell or curl.
    Healthcheck,
    /// Invite someone: print a one-time link, good for 3 hours, that
    /// registers a passkey. Adds the user if there's no such user. The way in
    /// for the first user, and back in for anyone who lost their passkeys:
    /// `podman exec exchequer-server /exchequer-server invite Alex`.
    Invite {
        /// Who it's for, e.g. `Alex`.
        name: String,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match Cli::parse().command.unwrap_or(Command::Serve) {
        Command::Openapi => {
            let doc = api::openapi();
            match doc.to_pretty_json() {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Mcp => {
            println!("{:#}", api::mcp_tools());
            ExitCode::SUCCESS
        }
        Command::SchemaVersion => {
            println!("{}", store::schema_version());
            ExitCode::SUCCESS
        }
        Command::Release => {
            println!("{}", api::release());
            ExitCode::SUCCESS
        }
        Command::Origin => match std::env::var("EXCHEQUER_ORIGIN") {
            Ok(origin) if !origin.is_empty() => {
                println!("{origin}");
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("error: EXCHEQUER_ORIGIN isn't set: passkeys need it");
                ExitCode::FAILURE
            }
        },
        Command::Healthcheck => match healthcheck().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("unhealthy: {err}");
                ExitCode::FAILURE
            }
        },
        Command::Invite { name } => match invite(&name).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Command::Serve => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
                )
                // Plain text under journald; colors only in a terminal.
                .with_ansi(std::io::stdout().is_terminal())
                .init();
            match serve().await {
                // Now: returning would wait for a backup it asked for, which
                // can take half an hour.
                Ok(()) => std::process::exit(0),
                Err(err) => {
                    tracing::error!("{err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

async fn invite(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let origin = config
        .origin
        .clone()
        .ok_or("EXCHEQUER_ORIGIN isn't set: passkeys need it")?;
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(config.db.connect_options())
        .await?;
    let problem = |p: api::problem::Problem| p.detail.unwrap_or(p.title);
    let mut tx = pool.begin().await?;
    let invited = api::invite(&mut tx, None, name).await.map_err(problem)?;
    tx.commit().await?;

    let user = &invited.user;
    if invited.added {
        println!("Added {}.", user.name);
    }
    let until = jiff::Timestamp::from_second(invited.invite.expires_at.unix_timestamp())?
        .to_zoned_datetime(config.zone)
        .strftime("%Y-%m-%d %H:%M %Z");
    println!(
        "Open this on {}'s device, before {until}, and create a passkey:",
        user.name
    );
    println!(
        "{}/#/invite/{}",
        origin.trim_end_matches('/'),
        invited.invite.code
    );
    Ok(())
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;

    // The database may still be starting: the first use waits for it.
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(30))
        .connect_lazy_with(config.db.connect_options());
    match config.zone.iana_name() {
        Some(zone) if zone != "UTC" => tracing::info!(zone, "time zone"),
        _ => tracing::warn!("no time zone (set TZ): dates are UTC"),
    }
    match &config.local_ai {
        Some(method) => tracing::info!(method, "local AI"),
        None => tracing::info!("local AI off"),
    }
    let remote = match &config.remote_ai {
        Some(r) => {
            let client = external_calls::decision::Client::new(
                &r.endpoint,
                &r.deployment,
                r.key.expose(),
                external_calls::decision::TIMEOUT,
            )
            .map_err(|e| format!("remote AI: {e}"))?;
            tracing::info!(
                deployment = r.deployment,
                concurrency = r.concurrency,
                "remote AI"
            );
            Some(std::sync::Arc::new(suggest_remote_ai::Remote::new(
                std::sync::Arc::new(client),
                r.concurrency,
            )))
        }
        None => {
            tracing::info!("remote AI off");
            None
        }
    };
    let timeout = std::time::Duration::from_secs(15);
    let mut price_sources: Vec<std::sync::Arc<dyn external_calls::prices::PriceSource>> =
        Vec::new();
    for s in &config.prices.sources {
        price_sources.push(match s {
            config::PriceSource::Tiingo { key } => std::sync::Arc::new(
                external_calls::prices::Tiingo::new(
                    external_calls::prices::Tiingo::URL,
                    key.expose(),
                    timeout,
                )
                .map_err(|e| format!("tiingo: {e}"))?,
            ),
            config::PriceSource::Ecb => std::sync::Arc::new(
                external_calls::prices::Ecb::new(external_calls::prices::Ecb::URL, timeout)
                    .map_err(|e| format!("ecb: {e}"))?,
            ),
        });
    }
    let pricing = api::Pricing::new(price_sources, config.prices.fresh_days);
    for name in &config.prices.unkeyed {
        tracing::info!(source = name, "price source off: no key");
    }
    tracing::info!(sources = pricing.names().join(","), "price sources");
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    let passkeys = match &config.origin {
        Some(origin) => {
            tracing::info!(origin, "passkey sign-in");
            Some(api::passkeys(origin)?)
        }
        None => {
            tracing::info!("passkey sign-in off: no EXCHEQUER_ORIGIN");
            None
        }
    };
    if std::env::var_os("BOOTSTRAP_TOKEN_FILE").is_some() {
        tracing::warn!(
            "BOOTSTRAP_TOKEN_FILE is no longer used: remove it and its secret; \
             `exchequer-server invite` makes invites"
        );
    }
    let manager = config
        .backup_manager
        .as_deref()
        .map(backup_client::Client::new);
    match &config.backup_manager {
        Some(url) => tracing::info!(url, "backup manager"),
        None => tracing::warn!("no EXCHEQUER_BACKUP_MANAGER: the server asks for no backups"),
    }
    let backups = manager
        .clone()
        .map_or_else(api::Backups::default, |client| {
            api::Backups::new(client, api::Waits::default())
        });
    let state = api::AppState {
        pool: pool.clone(),
        passkeys,
        agents: config.origin.as_deref().map(|o| {
            let identities = external_calls::identity::Client::default();
            api::Agents::new(o, std::sync::Arc::new(identities))
        }),
        zone: config.zone,
        suggestions: api::Suggestions::new(
            config
                .local_ai
                .as_deref()
                .and_then(suggest_local_ai::method),
        )
        .with_remote(remote),
        pricing,
        undo_days: config.undo_days,
        backups: backups.clone(),
    };
    let suggestions = state.suggestions.clone();
    let app = match &config.web_dir {
        Some(dir) => api::app_with_web(state, dir),
        None => api::app(state),
    };
    let gate = Gate::new(api::release());
    let upgrade = std::sync::Arc::new(upgrade::Upgrade {
        pool: pool.clone(),
        migrator: &store::MIGRATOR,
        release: api::release().to_owned(),
        manager,
        versions: Versions::from_env(),
        gate: gate.clone(),
    });
    let ready = gate.clone();
    tokio::spawn(async move {
        upgrade.finish().await;
        tracing::info!(schema = store::schema_version(), "database ready");
        api::jobs::interrupted(&pool).await;
        suggestions.start(pool.clone()).await;
        ready.open(app);
        tokio::spawn(backups.run(pool));
    });
    // The peer's address is a session's when no reverse proxy forwards one.
    let service = gate
        .router()
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    tracing::info!(bind = %config.bind, "listening");
    axum::serve(listener, service)
        .with_graceful_shutdown(shutdown())
        .await?;
    tracing::info!("stopped");
    Ok(())
}

/// `GET /healthz` on this container's own server, with a plain HTTP/1.0
/// request: a wildcard bind address is reached on loopback.
async fn healthcheck() -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let bind = std::env::var("EXCHEQUER_BIND").unwrap_or_else(|_| config::DEFAULT_BIND.into());
    let mut addr: std::net::SocketAddr = bind.parse()?;
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            std::net::SocketAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            std::net::SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        let mut stream = tokio::net::TcpStream::connect(addr).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&response).into_owned())
    })
    .await??;
    let line = status.lines().next().unwrap_or_default();
    if line.split(' ').nth(1) == Some("200") {
        Ok(())
    } else {
        Err(format!("{addr}: {line}").into())
    }
}

/// Resolves on Ctrl-C or SIGTERM (`podman stop`).
async fn shutdown() {
    let ctrl_c = tokio::signal::ctrl_c();
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("can install a SIGTERM handler");
    tokio::select! {
        _ = ctrl_c => {}
        _ = term.recv() => {}
    }
}
