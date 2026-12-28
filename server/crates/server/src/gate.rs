//! What the server answers until its database is ready: a page
//! that says it's updating, or that the update failed. It answers from the
//! start and never gives up, so nothing outside has to restart it; the health
//! check passes meanwhile.

use std::convert::Infallible;
use std::sync::{Arc, RwLock};

use api::problem::Problem;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{
    CACHE_CONTROL, REFERRER_POLICY, RETRY_AFTER, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::json;
use tokio::sync::Notify;
use tower::ServiceExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Starting,
    BackingUp,
    Updating,
}

/// Why an update failed, as anyone may read it: nobody can sign in yet, and
/// the error itself can quote the ledger. That's in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    NoManager,
    Backup,
    Check,
    Migration,
    CutShort,
    Bug,
}

impl Why {
    const ALL: [Self; 6] = [
        Self::NoManager,
        Self::Backup,
        Self::Check,
        Self::Migration,
        Self::CutShort,
        Self::Bug,
    ];

    /// How it's saved.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::NoManager => "no_manager",
            Self::Backup => "backup",
            Self::Check => "check",
            Self::Migration => "migration",
            Self::CutShort => "cut_short",
            Self::Bug => "bug",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.slug() == s)
    }

    const fn words(self) -> &'static str {
        match self {
            Self::NoManager => "No backup manager is set up.",
            Self::Backup => "The backup failed.",
            Self::Check => "A safety check failed.",
            Self::Migration => "The data couldn't be converted.",
            Self::CutShort => "The update was interrupted 3 times.",
            Self::Bug => "The server hit an internal error.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Updating {
        step: Step,
    },
    /// `works_with` is a release that still runs on this database.
    Failed {
        why: Why,
        works_with: Option<String>,
    },
    /// The database doesn't answer. The server keeps trying.
    NoDatabase,
    /// The database needs a newer release: at least `needs`.
    TooOld {
        needs: Option<String>,
    },
}

#[derive(Clone)]
pub struct Gate(Arc<Inner>);

struct Inner {
    release: String,
    now: RwLock<Now>,
    /// Told when someone asks to try again.
    again: Notify,
}

enum Now {
    Closed(Phase),
    Open(Router),
}

impl Gate {
    pub fn new(release: &str) -> Self {
        Self(Arc::new(Inner {
            release: release.to_owned(),
            now: RwLock::new(Now::Closed(Phase::Updating {
                step: Step::Starting,
            })),
            again: Notify::new(),
        }))
    }

    pub fn show(&self, phase: Phase) {
        *self.0.now.write().expect("not poisoned") = Now::Closed(phase);
    }

    /// From now on, `app` answers everything.
    pub fn open(&self, app: Router) {
        *self.0.now.write().expect("not poisoned") = Now::Open(app);
    }

    /// Resolves when someone presses *Try again*.
    pub async fn asked_again(&self) {
        self.0.again.notified().await;
    }

    /// Once for each failure, however often it's pressed.
    fn try_again(&self) {
        let mut now = self.0.now.write().expect("not poisoned");
        if matches!(*now, Now::Closed(Phase::Failed { .. })) {
            *now = Now::Closed(Phase::Updating {
                step: Step::Starting,
            });
            self.0.again.notify_one();
        }
    }

    #[cfg(test)]
    pub fn phase(&self) -> Option<Phase> {
        match &*self.0.now.read().expect("not poisoned") {
            Now::Closed(p) => Some(p.clone()),
            Now::Open(_) => None,
        }
    }

    pub fn router(&self) -> Router {
        Router::new().fallback(answer).with_state(self.clone())
    }
}

async fn answer(State(gate): State<Gate>, req: Request) -> Result<Response, Infallible> {
    // Also once it's open: someone else's page may still show the button.
    if req.method() == Method::POST && req.uri().path() == "/try-again" {
        gate.try_again();
        // Relative: nothing here knows the reverse proxy's prefix.
        return Ok(Redirect::to("./").into_response());
    }
    let phase = match &*gate.0.now.read().expect("not poisoned") {
        Now::Open(app) => Err(app.clone()),
        Now::Closed(phase) => Ok(phase.clone()),
    };
    match phase {
        Err(app) => app.oneshot(req).await,
        Ok(phase) => Ok(closed(&phase, &gate.0.release, req.uri().path())),
    }
}

fn closed(phase: &Phase, release: &str, path: &str) -> Response {
    let slug = match phase {
        Phase::Updating { .. } => "updating",
        Phase::Failed { .. } => "update-failed",
        Phase::NoDatabase => "database-unavailable",
        Phase::TooOld { .. } => "version-too-old",
    };
    let mut res = match path {
        // It's up, and restarting it would only cut an update short.
        "/healthz" => axum::Json(json!({ "status": slug.replace('-', " ") })).into_response(),
        "/version" => api::version().into_response(),
        p if p.starts_with("/api/") => Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            slug,
            &title(phase, release),
        )
        .into_response(),
        _ => (StatusCode::SERVICE_UNAVAILABLE, Html(page(phase, release))).into_response(),
    };
    let h = res.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if res.status() == StatusCode::SERVICE_UNAVAILABLE {
        res.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("5"));
    }
    res
}

fn title(phase: &Phase, release: &str) -> String {
    match phase {
        // Most starts have nothing to update.
        Phase::Updating {
            step: Step::Starting,
            ..
        } => format!("Starting version {release}"),
        Phase::Updating { .. } => format!("Updating to {release}"),
        Phase::Failed { .. } => format!("Update to {release} failed"),
        Phase::NoDatabase => "Database unavailable".to_owned(),
        Phase::TooOld { needs: Some(r) } => format!("Version {r} required"),
        Phase::TooOld { needs: None } => "Newer version required".to_owned(),
    }
}

/// Plain HTML that reloads itself: the web app may need the new API, and the
/// reload that finds the server ready opens it.
fn page(phase: &Phase, release: &str) -> String {
    let title = escaped(&title(phase, release));
    let (reload, lines, button) = match phase {
        Phase::Updating { step, .. } => {
            let lines = match step {
                Step::Starting => vec![],
                Step::BackingUp => vec!["Step 1 of 2: backing up the data.".to_owned()],
                Step::Updating => vec!["Step 2 of 2: updating the database.".to_owned()],
            };
            (3, lines, "")
        }
        Phase::Failed { why, works_with } => {
            let still = works_with
                .as_ref()
                .map(|r| format!(" and still works with {r}"))
                .unwrap_or_default();
            let lines = vec![
                format!("{} The data is unchanged{still}.", why.words()),
                "Details are in the server log.".to_owned(),
            ];
            (30, lines, TRY_AGAIN)
        }
        Phase::NoDatabase => {
            let line = "The server can't connect to the database. It keeps retrying.";
            (5, vec![line.to_owned()], "")
        }
        Phase::TooOld { needs } => {
            let needs = needs.as_ref().map_or_else(
                || "a newer version".to_owned(),
                |r| format!("at least version {r}"),
            );
            let line = format!("The database requires {needs}. This server is {release}.");
            (30, vec![line], "")
        }
    };
    let lines: String = lines
        .iter()
        .map(|l| format!("<p>{}</p>", escaped(l)))
        .collect();
    format!(
        "<!doctype html>
<html lang=\"en\">
<head>
<meta charset=\"utf-8\">
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
<meta http-equiv=\"refresh\" content=\"{reload}\">
<title>{title}</title>
<style>{STYLE}</style>
</head>
<body><main><h1>{title}</h1>{lines}{button}</main></body>
</html>
"
    )
}

const TRY_AGAIN: &str =
    "<form method=\"post\" action=\"try-again\"><button>Try again</button></form>";

/// The web app's look (web/src/lib/theme/tokens.css), without its files.
const STYLE: &str = "
:root { color-scheme: light dark; --bg: #f6f4ef; --surface: #fff; --border: #dcd7cb;
  --text: #1f2328; --muted: #636c76; --accent: #1f5f4a;
  --button: #d3e5da; --button-border: #a9c9b7; --button-text: #0f3a2b; }
@media (prefers-color-scheme: dark) { :root { --bg: #14171a; --surface: #1c2024;
  --border: #343b42; --text: #e6e8ea; --muted: #9aa4ae; --accent: #5cb595;
  --button: #24503f; --button-border: #24503f; --button-text: #eaf6f0; } }
body { margin: 0; padding: 1rem; background: var(--bg); color: var(--text);
  font: 0.875rem/1.45 system-ui, sans-serif; }
main { max-width: 28rem; margin: 15vh auto 0; padding: 1.5rem; background: var(--surface);
  border: 1px solid var(--border); border-radius: 8px; }
h1 { margin: 0 0 1rem; font: 600 1.75rem/1.2 'Iowan Old Style', Palatino, Georgia, serif; }
p { margin: 0.5rem 0 0; }
form { margin: 1.25rem 0 0; }
button { padding: 0.25rem 0.75rem; border: 1px solid var(--button-border);
  border-radius: 4px; background: var(--button); color: var(--button-text);
  font: inherit; font-weight: 600; cursor: pointer; }
";

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests;
