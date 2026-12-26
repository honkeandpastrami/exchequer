//! The API as a tool calls it: in-process, as the agent.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, header};
use serde_json::Value;
use time::Date;
use tower::ServiceExt;
use webauthn_rs::prelude::Url;

use crate::Agents;
use crate::auth::Principal;

/// The largest answer read: well past any page.
const MAX_ANSWER: usize = 64 * 1024 * 1024;

const JSON: &str = "application/json";

/// Why a tool can't answer, for the agent to read.
#[derive(Debug)]
pub struct Failed(pub String);

impl Failed {
    pub fn new(why: impl Into<String>) -> Self {
        Self(why.into())
    }

    fn internal() -> Self {
        Self::new("the server failed to answer")
    }
}

pub struct Api {
    pub router: Router,
    pub principal: Principal,
    pub today: Date,
    pub agents: Option<Agents>,
}

/// A query string under construction.
#[derive(Default, Clone)]
pub struct Params(Vec<(&'static str, String)>);

impl Params {
    pub fn with(mut self, key: &'static str, value: impl ToString) -> Self {
        self.0.push((key, value.to_string()));
        self
    }

    pub fn maybe(self, key: &'static str, value: Option<impl ToString>) -> Self {
        match value {
            Some(v) => self.with(key, v),
            None => self,
        }
    }

    pub fn each(mut self, key: &'static str, values: &[impl ToString]) -> Self {
        self.0.extend(values.iter().map(|v| (key, v.to_string())));
        self
    }
}

impl Api {
    pub async fn get(&self, path: &str, params: Params) -> Result<Value, Failed> {
        self.send(Method::GET, path, params, JSON, Body::empty())
            .await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, Failed> {
        self.send(
            Method::POST,
            path,
            Params::default(),
            JSON,
            Body::from(body.to_string()),
        )
        .await
    }

    /// Posts a file.
    pub async fn upload(&self, path: &str, params: Params, file: String) -> Result<Value, Failed> {
        let kind = "application/octet-stream";
        self.send(Method::POST, path, params, kind, Body::from(file))
            .await
    }

    /// Every item of a paged list.
    pub async fn all(&self, path: &str) -> Result<Vec<Value>, Failed> {
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = Params::default().with("limit", 500).maybe("cursor", cursor);
            let mut page = self.get(path, params).await?;
            if let Value::Array(more) = page["items"].take() {
                items.extend(more);
            }
            cursor = page["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                return Ok(items);
            }
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        params: Params,
        kind: &str,
        body: Body,
    ) -> Result<Value, Failed> {
        // Only its path and query are used: `Url` does the escaping.
        let mut url = Url::parse("http://api").map_err(|_| Failed::internal())?;
        url.set_path(path);
        if !params.0.is_empty() {
            url.query_pairs_mut().extend_pairs(&params.0);
        }
        let uri = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, kind)
            .body(body)
            .map_err(|_| Failed::internal())?;
        req.extensions_mut().insert(self.principal);
        let Ok(res) = self.router.clone().oneshot(req).await;
        let status = res.status();
        let bytes = to_bytes(res.into_body(), MAX_ANSWER)
            .await
            .map_err(|_| Failed::internal())?;
        let answer: Value = serde_json::from_slice(&bytes).map_err(|_| Failed::internal())?;
        if status.is_success() {
            Ok(answer)
        } else if status.is_server_error() {
            Err(Failed::internal())
        } else {
            let why = answer["detail"].as_str().or(answer["title"].as_str());
            Err(Failed::new(why.unwrap_or("not allowed")))
        }
    }
}
