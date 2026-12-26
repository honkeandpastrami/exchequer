//! AI agents signing in through the browser: OAuth from the metadata to a
//! revoked token. Needs `just db-up`.

use crate::common;

use axum::http::StatusCode;
use common::{AGENT, ORIGIN, Response, call, new_token, script_token};
use serde_json::{Value, json};
use sqlx::PgPool;

/// RFC 7636's example.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const CALLBACK: &str = "http://localhost:53122/callback";

fn request() -> Value {
    json!({
        "client_id": AGENT,
        "redirect_uri": CALLBACK,
        "response_type": "code",
        "code_challenge": CHALLENGE,
        "code_challenge_method": "S256",
        "state": "a b&c",
        "resource": format!("{ORIGIN}/mcp"),
    })
}

fn with(key: &str, value: Value) -> Value {
    let mut r = request();
    r[key] = value;
    r
}

async fn ask(pool: &PgPool, t: &str, action: &str, body: Value) -> Response {
    let path = format!("/api/v1/agents/{action}");
    call(pool, "POST", path).token(t).json(body).send().await
}

/// Approves the agent and returns its code.
async fn approve(pool: &PgPool, t: &str) -> String {
    let r = ask(pool, t, "approve", request()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let url = r.body["redirect_url"].as_str().unwrap().to_owned();
    let query = url.strip_prefix(&format!("{CALLBACK}?code=")).unwrap();
    let (code, rest) = query.split_once('&').unwrap();
    assert_eq!(rest, "state=a+b%26c&iss=https%3A%2F%2Fbooks.example.org");
    code.to_owned()
}

async fn token(pool: &PgPool, fields: &[(&str, &str)]) -> Response {
    call(pool, "POST", "/oauth/token").form(fields).send().await
}

async fn collect(pool: &PgPool, code: &str, verifier: &str) -> Response {
    token(
        pool,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", AGENT),
            ("code", code),
            ("redirect_uri", CALLBACK),
            ("code_verifier", verifier),
            ("resource", &format!("{ORIGIN}/mcp")),
        ],
    )
    .await
}

async fn refresh(pool: &PgPool, refresh_token: &str) -> Response {
    token(
        pool,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", AGENT),
            ("refresh_token", refresh_token),
        ],
    )
    .await
}

fn text(r: &Response, key: &str) -> String {
    r.body[key].as_str().unwrap().to_owned()
}

/// Signs an agent in; returns its access and refresh tokens.
pub async fn sign_in(pool: &PgPool, t: &str) -> (String, String) {
    let code = approve(pool, t).await;
    let r = collect(pool, &code, VERIFIER).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.body["token_type"], "Bearer");
    assert_eq!(r.body["expires_in"], 3600);
    (text(&r, "access_token"), text(&r, "refresh_token"))
}

/// Whether `/mcp` lets this token in.
async fn admitted(pool: &PgPool, token: &str) -> bool {
    let r = call(pool, "POST", "/mcp")
        .token(token)
        .header("host", "books.example.org")
        .header("accept", "application/json, text/event-stream")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await;
    match r.status {
        StatusCode::OK => true,
        StatusCode::UNAUTHORIZED => false,
        s => panic!("{s}: {}", r.body),
    }
}

async fn sessions(pool: &PgPool, t: &str) -> Vec<Value> {
    let r = call(pool, "GET", "/api/v1/sessions").token(t).send().await;
    let all = r.body.as_array().unwrap().clone();
    all.into_iter().filter(|s| s["kind"] == "agent").collect()
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_agent_finds_its_way_in(pool: PgPool) {
    let r = call(&pool, "POST", "/mcp").json(json!({})).send().await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let metadata = "/.well-known/oauth-protected-resource";
    assert_eq!(
        r.headers["www-authenticate"],
        format!("Bearer resource_metadata=\"{ORIGIN}{metadata}\"")
    );

    for path in [metadata.to_owned(), format!("{metadata}/mcp")] {
        let r = call(&pool, "GET", path).send().await;
        assert_eq!(r.body["resource"], format!("{ORIGIN}/mcp"));
        assert_eq!(r.body["authorization_servers"], json!([ORIGIN]));
    }
    // Under a path, clients ask here (RFC 8414 §3.1).
    let metadata = "/.well-known/oauth-authorization-server";
    for path in [metadata.to_owned(), format!("{metadata}/books")] {
        let r = call(&pool, "GET", path).send().await;
        assert_eq!(r.body["issuer"], ORIGIN);
        assert_eq!(r.body["token_endpoint"], format!("{ORIGIN}/oauth/token"));
        assert_eq!(r.body["client_id_metadata_document_supported"], true);
        assert_eq!(
            r.body["token_endpoint_auth_methods_supported"],
            json!(["none"])
        );
        assert_eq!(r.body["code_challenge_methods_supported"], json!(["S256"]));
    }

    // A proxy that passes on the path alone still leads here.
    let r = call(&pool, "GET", "/.well-known/openid-configuration")
        .send()
        .await;
    assert_eq!(r.body["issuer"], ORIGIN);
    assert_eq!(r.body["token_endpoint"], format!("{ORIGIN}/oauth/token"));
    assert_eq!(r.body["jwks_uri"], format!("{ORIGIN}/oauth/keys"));
    let r = call(&pool, "GET", "/oauth/keys").send().await;
    assert_eq!(r.body, json!({ "keys": [] }));

    let r = call(&pool, "GET", "/oauth/authorize?client_id=x&state=a%20b")
        .send()
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        r.headers["location"],
        format!("{ORIGIN}/#/connect?client_id=x&state=a%20b")
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn the_approver_sees_who_asks(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let r = ask(&pool, &t, "check", request()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        r.body,
        json!({
            "name": "Test Agent",
            "host": "agent.example",
            "redirect_host": "localhost",
            "local": true,
            "idle_days": 90,
            "decline_url": format!(
                "{CALLBACK}?error=access_denied&state=a+b%26c&iss=https%3A%2F%2Fbooks.example.org"
            ),
        })
    );
    let hosted = with("redirect_uri", json!("https://agent.example/callback"));
    let r = ask(&pool, &t, "check", hosted).await;
    assert_eq!(r.body["local"], false);

    for bad in [
        with("response_type", json!("token")),
        with("code_challenge_method", json!("plain")),
        with("code_challenge", json!("short")),
        with("resource", json!("https://other.example/mcp")),
        with("client_id", json!("https://unknown.example/id.json")),
        // Its document says it's another client.
        with("client_id", json!("https://evil.example/id.json")),
        with("client_id", json!("http://agent.example/id.json")),
        with("redirect_uri", json!("https://evil.example/callback")),
        with("redirect_uri", json!("javascript:alert(1)")),
        with("surprise", json!(1)),
    ] {
        for action in ["check", "approve"] {
            let r = ask(&pool, &t, action, bad.clone()).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        }
    }

    // Only a person approves.
    let (_, script) = script_token(&pool, "backup").await;
    for action in ["check", "approve"] {
        let r = ask(&pool, &script, action, request()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        let r = ask(&pool, "exq_nope", action, request()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn an_agents_token_opens_mcp_alone(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let (access, refresh_token) = sign_in(&pool, &t).await;
    assert!(admitted(&pool, &access).await);
    for other in [&refresh_token, &t, &script_token(&pool, "backup").await.1] {
        assert!(!admitted(&pool, other).await);
    }
    // The rest of the API takes neither of its tokens.
    for token in [&access, &refresh_token] {
        for path in ["/api/v1/accounts", "/api/v1/sessions", "/api/v1/me"] {
            let r = call(&pool, "GET", path).token(token).send().await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
        }
        for action in ["check", "approve"] {
            let r = ask(&pool, token, action, request()).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        }
    }
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_token_opens_what_its_access_says(pool: PgPool) {
    let (id, script) = script_token(&pool, "backup").await;
    let (agent, _) = sign_in(&pool, &new_token(&pool).await.1).await;
    let api = async |t: &str| {
        let r = call(&pool, "GET", "/api/v1/accounts").token(t).send().await;
        r.status == StatusCode::OK
    };
    assert!(api(&script).await && !admitted(&pool, &script).await);
    assert!(!api(&agent).await && admitted(&pool, &agent).await);

    sqlx::query("UPDATE api_token SET access = '{api,mcp}'")
        .execute(&pool)
        .await
        .unwrap();
    for t in [&script, &agent] {
        assert!(api(t).await && admitted(&pool, t).await);
    }
    let listed = sessions(&pool, &script).await;
    assert!(listed.iter().all(|s| s["access"] == json!(["api", "mcp"])));

    sqlx::query("UPDATE api_token SET access = '{mcp}' WHERE id = $1::uuid")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!api(&script).await && admitted(&pool, &script).await);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_code_works_once_for_whoever_asked(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let refused = |r: Response| {
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        assert_eq!(r.body["error"], "invalid_grant");
    };
    let code = approve(&pool, &t).await;
    assert_eq!(collect(&pool, &code, VERIFIER).await.status, StatusCode::OK);
    refused(collect(&pool, &code, VERIFIER).await);

    // A wrong try uses it up.
    let code = approve(&pool, &t).await;
    refused(collect(&pool, &code, &"x".repeat(43)).await);
    refused(collect(&pool, &code, VERIFIER).await);

    let code = approve(&pool, &t).await;
    sqlx::query("UPDATE agent_code SET expires_at = now()")
        .execute(&pool)
        .await
        .unwrap();
    refused(collect(&pool, &code, VERIFIER).await);

    let r = token(&pool, &[("grant_type", "password")]).await;
    assert_eq!(r.body["error"], "unsupported_grant_type");
    let r = token(&pool, &[]).await;
    assert_eq!(r.body["error"], "invalid_request");
    let other = [("grant_type", "refresh_token"), ("resource", "https://x")];
    assert_eq!(token(&pool, &other).await.body["error"], "invalid_target");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn refreshing_keeps_an_agent_in(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let (_, first) = sign_in(&pool, &t).await;
    sqlx::query("UPDATE api_token SET expires_at = now() + interval '1 day' WHERE kind = 'agent'")
        .execute(&pool)
        .await
        .unwrap();
    let r = refresh(&pool, &first).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let (access, second) = (text(&r, "access_token"), text(&r, "refresh_token"));
    assert_ne!(first, second);
    assert!(admitted(&pool, &access).await);
    let (extended,): (bool,) = sqlx::query_as(
        "SELECT expires_at > now() + interval '89 days' FROM api_token WHERE kind = 'agent'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(extended);

    // The same agent asking twice at once.
    assert_eq!(refresh(&pool, &first).await.status, StatusCode::OK);
    // Long after, someone else has the token: nobody keeps it.
    sqlx::query("UPDATE agent_secret SET used_at = used_at - interval '5 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    let r = refresh(&pool, &first).await;
    assert_eq!(r.body["error"], "invalid_grant");
    assert!(!admitted(&pool, &access).await);
    assert_eq!(refresh(&pool, &second).await.body["error"], "invalid_grant");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn agents_are_listed_and_signed_out(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let (access, refresh_token) = sign_in(&pool, &t).await;
    let listed = sessions(&pool, &t).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["agent"], "Test Agent");

    let path = format!("/api/v1/sessions/{}", listed[0]["id"].as_str().unwrap());
    let r = call(&pool, "DELETE", path).token(&t).send().await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(!admitted(&pool, &access).await);
    let r = refresh(&pool, &refresh_token).await;
    assert_eq!(r.body["error"], "invalid_grant");
    assert!(sessions(&pool, &t).await.is_empty());

    // The agent signs itself out.
    let (access, _) = sign_in(&pool, &t).await;
    for _ in 0..2 {
        let r = call(&pool, "POST", "/oauth/revoke")
            .form(&[("token", &access)])
            .send()
            .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!admitted(&pool, &access).await);
    }

    // The kill switch, for what was approved and not collected too.
    let (access, _) = sign_in(&pool, &t).await;
    let code = approve(&pool, &t).await;
    let r = call(&pool, "POST", "/api/v1/revoke-all")
        .token(&t)
        .send()
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!admitted(&pool, &access).await);
    let r = collect(&pool, &code, VERIFIER).await;
    assert_eq!(r.body["error"], "invalid_grant");
}

/// Whoever approved an agent takes it with them.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_removed_users_agents_stop(pool: PgPool) {
    let (_, t) = new_token(&pool).await;
    let (access, _) = sign_in(&pool, &t).await;
    let code = approve(&pool, &t).await;
    let users = call(&pool, "GET", "/api/v1/users").token(&t).send().await;
    let path = format!("/api/v1/users/{}", users.body[0]["id"].as_str().unwrap());
    let r = call(&pool, "DELETE", path).token(&t).send().await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(!admitted(&pool, &access).await);
    let r = collect(&pool, &code, VERIFIER).await;
    assert_eq!(r.body["error"], "invalid_grant");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn off_without_an_origin(pool: PgPool) {
    for (method, path) in [
        ("POST", "/mcp"),
        ("GET", "/oauth/authorize"),
        ("GET", "/.well-known/oauth-protected-resource"),
        ("GET", "/.well-known/oauth-authorization-server"),
    ] {
        let r = call(&pool, method, path).passkeys_off().send().await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
    }
}
