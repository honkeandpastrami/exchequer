//! Calls the app in-process, as a client would.

mod audited;
pub mod authenticator;
pub mod household;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use external_calls::identity::{Error, Identify, Identity};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

/// Where the web app is served, for passkeys.
pub const ORIGIN: &str = "https://books.example.org";

/// The identity document of the agent the tests sign in.
pub const AGENT: &str = "https://agent.example/id.json";

/// Stands in for the web: `AGENT`'s document, one that claims to be it, and
/// nothing else.
pub struct Known;

impl Identify for Known {
    fn identity(&self, url: &str) -> Result<Identity, Error> {
        if ![
            "https://agent.example/id.json",
            "https://evil.example/id.json",
        ]
        .contains(&url)
        {
            return Err(Error::Status(404));
        }
        Ok(Identity {
            client_id: AGENT.to_owned(),
            client_name: Some("Test Agent".to_owned()),
            redirect_uris: vec![
                "https://agent.example/callback".to_owned(),
                "http://localhost/callback".to_owned(),
            ],
        })
    }
}

pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Response {
    pub fn etag(&self) -> String {
        self.headers[header::ETAG].to_str().unwrap().to_owned()
    }

    pub fn id(&self) -> String {
        self.body["id"].as_str().unwrap().to_owned()
    }
}

/// A request under construction.
pub struct Call<'a> {
    pool: &'a PgPool,
    method: &'a str,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Value>,
    bytes: Option<Vec<u8>>,
    suggestions: Option<api::Suggestions>,
    pricing: Option<api::Pricing>,
    backups: api::Backups,
    passkeys_off: bool,
    form: Option<String>,
}

pub fn call<'a>(pool: &'a PgPool, method: &'a str, path: impl Into<String>) -> Call<'a> {
    Call {
        pool,
        method,
        path: path.into(),
        headers: vec![],
        body: None,
        bytes: None,
        suggestions: None,
        pricing: None,
        backups: api::Backups::default(),
        passkeys_off: false,
        form: None,
    }
}

impl Call<'_> {
    pub fn token(mut self, token: &str) -> Self {
        self.headers
            .push((header::AUTHORIZATION.to_string(), format!("Bearer {token}")));
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn if_match(self, etag: &str) -> Self {
        self.header("if-match", etag)
    }

    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    /// Another suggestion stack than the default (e.g. with remote AI).
    pub fn suggestions(mut self, s: api::Suggestions) -> Self {
        self.suggestions = Some(s);
        self
    }

    /// Price sources (by default, none).
    pub fn pricing(mut self, p: api::Pricing) -> Self {
        self.pricing = Some(p);
        self
    }

    /// A backup manager (by default, none).
    pub fn backups(mut self, b: &api::Backups) -> Self {
        self.backups = b.clone();
        self
    }

    /// A server without `EXCHEQUER_ORIGIN`: no passkeys.
    pub fn passkeys_off(mut self) -> Self {
        self.passkeys_off = true;
        self
    }

    /// A form's fields, already escaped.
    pub fn form(mut self, fields: &[(&str, &str)]) -> Self {
        let fields: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.form = Some(fields.join("&"));
        self
    }

    /// A raw body, e.g. an uploaded file.
    pub fn bytes(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.bytes = Some(body.into());
        self
    }

    pub async fn send(self) -> Response {
        let suggestions = self.suggestions.clone().unwrap_or_default();
        let (pool, after) = (self.pool, format!("after {} {}", self.method, self.path));
        let r = self.sent(suggestions.clone()).await;
        suggestions.settled().await;
        audited::check(pool, &after).await;
        r
    }

    /// Without waiting for what goes on in the background.
    pub async fn send_only(self) -> Response {
        let suggestions = self.suggestions.clone().unwrap_or_default();
        self.sent(suggestions).await
    }

    async fn sent(self, suggestions: api::Suggestions) -> Response {
        let app = api::app(api::AppState {
            pool: self.pool.clone(),
            passkeys: (!self.passkeys_off).then(|| api::passkeys(ORIGIN).unwrap()),
            agents: (!self.passkeys_off).then(|| api::Agents::new(ORIGIN, Arc::new(Known))),
            zone: jiff::tz::TimeZone::get("America/New_York").unwrap(),
            suggestions,
            pricing: self.pricing.unwrap_or_default(),
            undo_days: 90,
            backups: self.backups,
        });
        let mut req = Request::builder().method(self.method).uri(&self.path);
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        let req = match (self.body.or(self.form.map(Value::String)), self.bytes) {
            (Some(Value::String(form)), _) => req
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(form)),
            (Some(b), _) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            (None, Some(b)) => req
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(b)),
            (None, None) => req.body(Body::empty()),
        }
        .unwrap();
        audited::watch(self.pool).await;
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let request = format!("{} {}", self.method, self.path);
        audited::check(self.pool, &request).await;
        no_adjusting_counterparty(self.pool, &bytes, &request).await;
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&bytes)))
        };
        Response {
            status,
            headers,
            body,
        }
    }
}

/// No response, in any test, mentions what opening balances and
/// reconciliations are stored against: to a client they're on one account,
/// with no other party.
async fn no_adjusting_counterparty(pool: &PgPool, body: &[u8], request: &str) {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id::text FROM counterparty WHERE system IN ('opening_balances', 'reconciliation')",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 2);
    let body = String::from_utf8_lossy(body);
    for id in ids {
        assert!(!body.contains(&id), "{request} shows {id}: {body}");
    }
}

/// The user tests' tokens belong to, added on first use.
pub const TESTER: &str = "Tester";

/// A token for `TESTER`, as if they signed a browser in; returns `(id, token)`.
pub async fn new_token(pool: &PgPool) -> (String, String) {
    token_of(pool, store::tokens::NewToken::Browser(None)).await
}

/// A script's token for `TESTER`; returns `(id, token)`.
pub async fn script_token(pool: &PgPool, name: &str) -> (String, String) {
    token_of(pool, store::tokens::NewToken::Script(name)).await
}

async fn token_of(pool: &PgPool, new: store::tokens::NewToken<'_>) -> (String, String) {
    // Before a test can hold a lock that this would wait for.
    audited::watch(pool).await;
    let (user,): (uuid::Uuid,) = sqlx::query_as(
        "INSERT INTO app_user (id, name) VALUES ($1, $2)
         ON CONFLICT (name) WHERE removed_at IS NULL DO UPDATE SET name = excluded.name
         RETURNING id",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(TESTER)
    .fetch_one(pool)
    .await
    .unwrap();
    let secret = api::auth::generate(api::auth::Kind::Token).unwrap();
    store::tokens::insert(
        pool,
        ledger::TokenId::from_uuid(secret.id),
        new,
        &secret.hash,
        ledger::UserId::from_uuid(user),
        time::OffsetDateTime::now_utc() + time::Duration::days(30),
    )
    .await
    .unwrap();
    (secret.id.to_string(), secret.text)
}
