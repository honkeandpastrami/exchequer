//! `/mcp`, as an agent uses it: a real MCP client over HTTP, signed in
//! through the browser. Needs `just db-up`.

use std::sync::Arc;

use crate::adjustments::set_up as adjusted;
use crate::agents::sign_in;
use crate::common;
use crate::imports::{CARD, ofx};

use common::household::{H, create};
use common::{Known, ORIGIN, call};
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ProtocolVersion};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RoleClient, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};
use sqlx::PgPool;

/// Serves the app and returns its MCP address.
async fn serve(pool: &PgPool) -> String {
    let app = api::app(api::AppState {
        pool: pool.clone(),
        passkeys: None,
        agents: Some(api::Agents::new(ORIGIN, Arc::new(Known))),
        zone: jiff::tz::TimeZone::get("America/New_York").unwrap(),
        suggestions: api::Suggestions::default(),
        pricing: api::Pricing::default(),
        undo_days: 90,
        backups: api::Backups::default(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}/mcp")
}

fn transport(url: String, token: &str) -> StreamableHttpClientTransport<reqwest::Client> {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let config = StreamableHttpClientTransportConfig::with_uri(url).auth_header(token);
    StreamableHttpClientTransport::with_client(http, config)
}

struct Agent(RunningService<RoleClient, ()>);

impl Agent {
    async fn new(pool: &PgPool, t: &str) -> Self {
        let (access, _) = sign_in(pool, t).await;
        let transport = transport(serve(pool).await, &access);
        let mode = ClientLifecycleMode::Discover {
            preferred_versions: vec![ProtocolVersion::LATEST],
        };
        Self(().serve_with_lifecycle(transport, mode).await.unwrap())
    }

    /// A tool's answer, or its error.
    async fn try_call(&self, tool: &'static str, args: Value) -> Result<Value, String> {
        let mut req = CallToolRequestParams::new(tool);
        req.arguments = args.as_object().cloned();
        let r = self.0.call_tool(req).await.unwrap();
        let text = r.content[0].as_text().unwrap().text.clone();
        if r.is_error == Some(true) {
            Err(text)
        } else {
            Ok(serde_json::from_str(&text).unwrap())
        }
    }

    async fn call(&self, tool: &'static str, args: Value) -> Value {
        self.try_call(tool, args).await.unwrap()
    }
}

/// Alex spends $80 of their own on the household, and $5 on Alex.
async fn household(pool: &PgPool) -> (H, String) {
    let h = H::new(pool).await;
    let mut ids = Vec::new();
    for (date, qty, purpose) in [
        ("2026-03-02", "80.00", &h.household),
        ("2026-04-02", "5.00", &h.alex),
    ] {
        let extra = json!({ "category_id": h.shopping, "purpose_id": purpose });
        let (from, to) = (h.acct(&h.alex_checking), ("counterparty_id", &*h.store));
        let r = h.tx(pool, date, from, to, qty, extra).await;
        assert_eq!(r.status, axum::http::StatusCode::CREATED, "{}", r.body);
        ids.push(r.id());
    }
    (h, ids.remove(0))
}

/// The committed list must match the code. Regenerate it with `just spec`.
#[test]
fn committed_tools_are_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../api/mcp.json");
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == format!("{:#}\n", api::mcp_tools()),
        "api/mcp.json is out of date: run `just spec`"
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn lists_its_tools(pool: PgPool) {
    let (_, t) = common::new_token(&pool).await;
    let agent = Agent::new(&pool, &t).await;
    let tools = agent.0.list_all_tools().await.unwrap();
    assert_eq!(json!(tools), api::mcp_tools()["tools"]);
    for tool in &tools {
        let hints = tool.annotations.as_ref().unwrap();
        let discards = tool.name == "discard_import";
        assert_eq!(hints.destructive_hint, Some(discards), "{}", tool.name);
        let reads = tool.name.starts_with("get_")
            || matches!(
                &*tool.name,
                "search_transactions" | "summarize_transactions"
            );
        assert_eq!(hints.read_only_hint, Some(reads), "{}", tool.name);
    }
}

/// Clients older than the stateless protocol start with `initialize`.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn older_clients_work(pool: PgPool) {
    let (_, t) = common::new_token(&pool).await;
    let (access, _) = sign_in(&pool, &t).await;
    let client = ().serve(transport(serve(&pool).await, &access)).await.unwrap();
    let r = client
        .call_tool(CallToolRequestParams::new("get_overview"))
        .await
        .unwrap();
    assert_ne!(r.is_error, Some(true));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn overview(pool: PgPool) {
    let (h, _) = household(&pool).await;
    let path = format!("/api/v1/accounts/{}", h.alex_credit);
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = call(&pool, "POST", format!("{path}/numbers"))
        .token(&h.t)
        .if_match(&etag)
        .json(json!({ "number": "4111000011112222" }))
        .send()
        .await;
    assert!(r.status.is_success(), "{}", r.body);
    let agent = Agent::new(&pool, &h.t).await;
    let o = agent.call("get_overview", json!({})).await;
    let accounts = o["accounts"].as_array().unwrap();
    let credit = accounts
        .iter()
        .find(|a| a["name"] == "Alex Credit")
        .unwrap();
    assert_eq!(credit["owner"], "Alex");
    assert_eq!(credit["numbers"], json!(["2222"]));
    assert_eq!(o["categories"], json!(["Shopping"]));
    assert_eq!(o["commodities"][0]["code"], "USD");
    assert_eq!(o["parties"].as_array().unwrap().len(), 3);
    assert!(!o.to_string().contains("4111000011112222"));
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn transactions(pool: PgPool) {
    let (h, id) = household(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let found = agent
        .call(
            "search_transactions",
            json!({ "account": ["alex checking"], "purpose": ["Household"], "kind": ["expense"] }),
        )
        .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1, "{found}");
    assert_eq!(
        found["totals"],
        json!([{ "commodity": "USD", "amount": "-80.00" }])
    );
    let split = &found["items"][0]["splits"][0];
    assert_eq!(split["from"]["account"], "Alex · Alex Checking");
    assert_eq!(split["to"]["counterparty"], "Store");
    assert_eq!(split["category"], "Shopping");
    assert_eq!(split["purpose"], "Household");

    // Every page adds up to the same.
    let first = agent
        .call("search_transactions", json!({ "limit": 1 }))
        .await;
    assert_eq!(first["totals"][0]["amount"], "-85.00");
    let next = json!({ "limit": 1, "cursor": first["next_cursor"] });
    let second = agent.call("search_transactions", next).await;
    assert_eq!(second["items"][0]["id"], id.as_str());
    assert_eq!(second["totals"], first["totals"]);

    let none = json!({ "category": ["none"] });
    let found = agent.call("search_transactions", none).await;
    assert_eq!(found["items"], json!([]));

    // Edited, it says so.
    let path = format!("/api/v1/transactions/{id}");
    let before = h.send(&pool, "GET", &path, None).await;
    let splits = before.body["splits"].as_array().unwrap().iter().map(|s| {
        json!({ "from": s["from"], "to": s["to"], "category_id": s["category_id"],
                "purpose_id": s["purpose_id"] })
    });
    let r = call(&pool, "PUT", &path)
        .token(&h.t)
        .if_match(&before.etag())
        .json(json!({
            "date": "2026-03-02",
            "description": "Groceries",
            "splits": splits.collect::<Vec<_>>(),
        }))
        .send()
        .await;
    assert!(r.status.is_success(), "{}", r.body);
    let one = agent.call("get_transaction", json!({ "id": id })).await;
    assert_eq!(one["description"], "Groceries");
    assert_eq!(one["bank_rows"], json!([]));
    let edit = &one["edits"][0];
    assert_eq!(edit["by"], common::TESTER);
    assert_eq!(edit["changes"][0]["before"]["description"], "x");
    let history = agent.call("get_history", json!({})).await;
    assert_eq!(history["items"][0], *edit);
    assert_eq!(
        edit["changes"][0]["after"]["splits"][0]["category"],
        "Shopping"
    );
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn summaries_and_balances(pool: PgPool) {
    let (h, _) = household(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let by = json!({ "kind": ["expense"], "group_by": ["purpose", "category"], "bucket": "month" });
    let s = agent.call("summarize_transactions", by).await;
    assert_eq!(
        s["rows"],
        json!([
            { "bucket": "2026-03-01", "purpose": "Household", "category": "Shopping",
              "commodity": "USD", "amount": "-80.00" },
            { "bucket": "2026-04-01", "purpose": "Alex", "category": "Shopping",
              "commodity": "USD", "amount": "-5.00" },
        ])
    );

    let on = json!({ "date": "2026-03-31", "value_in": "usd" });
    let b = agent.call("get_balances", on).await;
    assert_eq!(b["balances"][0]["account"], "Alex · Alex Checking");
    assert_eq!(b["balances"][0]["balance"], "-80.00");
    assert_eq!(b["total"], "-80.00");
    assert_eq!(b["without_value"], 0);

    let over = json!({ "from": "2026-03-01", "date": "2026-04-30", "bucket": "month" });
    let b = agent.call("get_balances", over).await;
    let amounts: Vec<_> = b["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["amount"])
        .collect();
    assert_eq!(amounts, ["-80.00", "-85.00"], "{b}");
    let valued = json!({
        "from": "2026-03-01", "date": "2026-04-15", "bucket": "month", "value_in": "USD",
        "account": ["Alex Checking"],
    });
    let b = agent.call("get_balances", valued).await;
    let dates = b["dates"].as_array().unwrap();
    assert_eq!(dates[0]["date"], "2026-03-31");
    assert_eq!(dates[1]["date"], "2026-04-15");
    assert_eq!(dates[1]["total"], "-85.00");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn balance_checks(pool: PgPool) {
    let (h, id) = household(&pool).await;
    // The bank never saw the $80.
    let check = json!({
        "account_id": h.alex_checking, "commodity_id": h.usd, "date": "2026-03-31",
        "amount": "0.00",
    });
    let check = create(&pool, &h.t, "/api/v1/balance-checks", check).await;
    let agent = Agent::new(&pool, &h.t).await;
    let open = json!({ "account": "Alex · Alex Checking", "open": true });
    let list = agent.call("get_balance_checks", open).await;
    assert_eq!(list["items"][0]["difference"], "-80.00");
    let one = agent
        .call("get_balance_checks", json!({ "id": check }))
        .await;
    assert_eq!(one["account"], "Alex · Alex Checking");
    assert_eq!(
        one["candidates"][0]["splits"][0]["transaction_id"],
        id.as_str()
    );
    assert_eq!(one["transactions"][0]["id"], id.as_str());
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn adjustments_are_on_one_account(pool: PgPool) {
    let h = H::new(&pool).await;
    adjusted(&h, &pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let adjustment = |kind: &str, amount: &str| {
        json!({ "type": kind, "account": "Alex · Alex Checking", "commodity": "USD",
                "amount": amount })
    };
    let expected = [
        adjustment("reconciliation", "-20.00"),
        adjustment("opening_balance", "100.00"),
    ];
    let found = agent
        .call("search_transactions", json!({ "kind": ["adjustment"] }))
        .await;
    for (t, expected) in found["items"].as_array().unwrap().iter().zip(&expected) {
        assert_eq!(&t["adjustment"], expected);
        assert_eq!(t["splits"], json!([]));
        let one = agent
            .call("get_transaction", json!({ "id": t["id"] }))
            .await;
        assert_eq!(&one["adjustment"], expected);
    }
    assert_eq!(found["items"].as_array().unwrap().len(), 2);

    // What they're stored against is no counterparty to an agent.
    for name in ["Reconciliation", "Opening balances"] {
        let e = agent
            .try_call("search_transactions", json!({ "counterparty": [name] }))
            .await
            .unwrap_err();
        assert!(e.contains("no counterparty named"), "{e}");
    }
    let sums = agent
        .call(
            "summarize_transactions",
            json!({ "group_by": ["counterparty"] }),
        )
        .await;
    assert_eq!(sums["rows"].as_array().unwrap().len(), 1, "{sums}");
    assert_eq!(sums["rows"][0]["counterparty"], Value::Null);
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn settlement(pool: PgPool) {
    let (h, id) = household(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let march = json!({ "month": "2026-03", "party": "Alex" });
    let s = agent.call("get_settlement", march).await;
    let edge = &s["edges"][0];
    assert_eq!(
        (&edge["child"], &edge["parent"]),
        (&json!("Alex"), &json!("Household"))
    );
    assert_eq!(edge["outstanding"], "-80.00");
    assert_eq!(edge["lines"][0]["transaction_id"], id.as_str());
    assert_eq!(edge["lines"][0]["description"], "x");
    assert_eq!(s["household"]["expenses"][0]["category"], "Shopping");
    assert_eq!(s["currency"], "USD");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn imports(pool: PgPool) {
    let h = H::new(&pool).await;
    let file = "Date,Description,Amount,Account Number\n\
                03/01/2026,COFFEE,-4.50,4111000011112222\n\
                03/02/2026,PAYROLL,1500.00,4111000011112222\n";
    let r = call(
        &pool,
        "POST",
        format!("/api/v1/imports?account_id={}", h.alex_checking),
    )
    .token(&h.t)
    .bytes(file)
    .send()
    .await;
    assert!(r.status.is_success(), "{}", r.body);
    let agent = Agent::new(&pool, &h.t).await;
    let list = agent.call("get_imports", json!({})).await;
    assert_eq!(list["items"][0]["id"], r.id());
    let one = agent
        .call("get_imports", json!({ "id": r.id(), "limit": 1 }))
        .await;
    assert_eq!(one["statements"][0]["account"], "Alex · Alex Checking");
    let row = &one["rows"][0];
    assert_eq!(row["description"], "COFFEE");
    assert_eq!(row["state"], "incomplete");
    assert_eq!(row["raw"]["Account Number"], "…2222", "{row}");
    let next = json!({ "id": r.id(), "limit": 1, "cursor": one["next_cursor"] });
    let rest = agent.call("get_imports", next).await;
    assert_eq!(rest["rows"][0]["description"], "PAYROLL");
    assert!(!one.to_string().contains("4111000011112222"));
}

/// An agent sends a file, a person commits it, and each step says who did it.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_file_is_sent_for_review(pool: PgPool) {
    let h = H::new(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let file = json!({
        "file_name": "march.csv",
        "content": "Date,Description,Amount\n2026-03-01,\"COFFEE, ÉTÉ\",-4.50\n",
        "account": "alex checking",
    });
    let sent = agent.call("stage_import", file.clone()).await;
    let id = sent["id"].as_str().unwrap();
    assert_eq!(sent["review_url"], format!("{ORIGIN}/#/imports/{id}"));
    assert_eq!(
        (&sent["by"], &sent["via"]),
        (&json!(common::TESTER), &json!("Test Agent"))
    );
    assert_eq!(sent["already_there"], Value::Null);
    // Its account is a suggestion for a person to confirm.
    let statement = &sent["statements"][0];
    assert_eq!(statement["account"], "Alex · Alex Checking");
    assert_eq!(statement["account_suggested"], true);
    assert_eq!(statement["state"], "unconfirmed");
    let rows = agent.call("get_imports", json!({ "id": id })).await;
    assert_eq!(rows["rows"][0]["description"], "COFFEE, ÉTÉ");

    // Sent again, it's there once.
    let again = agent.call("stage_import", file).await;
    assert_eq!(again["id"], id);
    assert_eq!(again["already_there"], true);
    let found = agent.call("search_transactions", json!({})).await;
    assert_eq!(found["items"], json!([]));

    // On the web: Alex reviews it and commits it.
    let path = format!("/api/v1/imports/{id}");
    let patch = async |path: String, body: Value| {
        let etag = h
            .send(&pool, "GET", &format!("/api/v1/imports/{id}"), None)
            .await
            .etag();
        let r = call(&pool, "PATCH", path).token(&h.t).if_match(&etag);
        let r = r.json(body).send().await;
        assert!(r.status.is_success(), "{}", r.body);
    };
    patch(format!("{path}/statements/0"), json!({ "confirmed": true })).await;
    let labels = json!({ "counterparty_id": h.store, "category_id": h.shopping,
                         "purpose_id": h.alex });
    patch(format!("{path}/rows/0/0"), labels).await;
    let import = h.send(&pool, "GET", &path, None).await;
    assert_eq!(import.body["readiness"]["state"], "ready");
    let r = call(&pool, "POST", format!("{path}/commit"))
        .token(&h.t)
        .if_match(&import.etag())
        .send()
        .await;
    assert!(r.status.is_success(), "{}", r.body);

    let history = agent.call("get_history", json!({})).await;
    let op = &history["items"][0];
    assert_eq!(
        (&op["by"], &op["via"]),
        (&json!(common::TESTER), &Value::Null)
    );
    assert_eq!(
        op["uploaded"],
        json!({ "by": common::TESTER, "via": "Test Agent" })
    );
    assert_eq!(op["changes"].as_array().unwrap().len(), 1);
    assert_eq!(op["changes"][0]["before"]["file_name"], "march.csv");
    assert_eq!(op["changes"][0]["after"]["added"], 1);
    assert_eq!(op["undoable"], false);
    let found = agent.call("search_transactions", json!({})).await;
    let one = json!({ "id": found["items"][0]["id"] });
    let one = agent.call("get_transaction", one).await;
    assert_eq!(one["edits"][0], *op);
}

/// A person and an agent work on the same staged rows, and only the person
/// confirms: what the agent sets waits, even over what was confirmed.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn rows_are_edited_together(pool: PgPool) {
    let h = H::new(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    // Alex uploads the file, and picks its account.
    let csv = "Date,Description,Amount\n2026-03-01,COFFEE,-4.50\n\
               2026-03-02,GROCER,-80.00\n2026-03-03,CARD PAYMENT,-30.00\n";
    let upload = format!("/api/v1/imports?account_id={}", h.alex_checking);
    let up = call(&pool, "POST", upload).token(&h.t).bytes(csv);
    let up = up.send().await;
    assert!(up.status.is_success(), "{}", up.body);
    let id = up.id();
    let path = format!("/api/v1/imports/{id}");
    let rows = async || {
        h.send(&pool, "GET", &format!("{path}/rows"), None)
            .await
            .body["items"]
            .clone()
    };
    let patch = async |at: &str, body: Value| {
        let etag = h.send(&pool, "GET", &path, None).await.etag();
        let r = call(&pool, "PATCH", format!("{path}/rows/{at}"));
        let r = r.token(&h.t).if_match(&etag).json(body).send().await;
        assert!(r.status.is_success(), "{}", r.body);
        r.body
    };
    let labels =
        json!({ "counterparty_id": h.store, "category_id": h.shopping, "purpose_id": h.alex });
    assert_eq!(patch("0/0", labels).await["state"], "ready");

    let before = h.send(&pool, "GET", &path, None).await.etag();
    let same = call(&pool, "GET", &path).token(&h.t);
    let same = same.header("if-none-match", &before).send().await;
    assert_eq!(same.status, 304);

    let edited = agent
        .call(
            "edit_import_rows",
            json!({ "id": id, "rows": [
                { "statement": 0, "position": 0, "tags": ["Coffee"], "description": "Coffee" },
                { "statement": 0, "position": 1, "splits": [
                    { "amount": "50.00", "counterparty": h.store, "category": "shopping",
                      "purpose": "Alex" },
                    { "amount": "30.00", "counterparty": "none", "category": "Shopping",
                      "purpose": "Alex", "description": "Soap" },
                ] },
                { "statement": 0, "position": 2, "transfer_account": "Alex Credit" },
            ] }),
        )
        .await;
    assert_eq!(edited["review_url"], format!("{ORIGIN}/#/imports/{id}"));
    assert_eq!(edited["rows"].as_array().unwrap().len(), 3);
    assert_eq!(edited["rows"][2]["transfer_account"], "Alex · Alex Credit");
    assert_eq!(edited["rows"][1]["splits"][1]["description"], "Soap");
    // One change, however many rows.
    let changed = call(&pool, "GET", &path).token(&h.t);
    let changed = changed.header("if-none-match", &before).send().await;
    assert_eq!(changed.status, 200);

    // Each waits for Alex, the one that was ready included.
    let now = rows().await;
    for r in now.as_array().unwrap() {
        assert_eq!(r["state"], "unconfirmed", "{r}");
        assert_eq!(r["agent_edits"]["agent"]["name"], "Test Agent");
    }
    assert_eq!(
        now[0]["agent_edits"]["fields"],
        json!(["description", "tags"])
    );
    // What Alex sets is Alex's; the rest still waits.
    let r = patch("0/0", json!({ "tags": ["Cafe"] })).await;
    assert_eq!(r["agent_edits"]["fields"], json!(["description"]));
    assert_eq!(r["state"], "unconfirmed");
    let r = patch("0/0", json!({ "confirmed": true })).await;
    assert_eq!(r["state"], "ready");
    // Left out by the agent, a row isn't quietly gone; nor is a confirmed
    // one changed without saying so.
    let omit = json!({ "id": id, "rows": [{ "statement": 0, "position": 0, "decision": "omit" }] });
    agent.call("edit_import_rows", omit).await;
    let r = rows().await[0].clone();
    assert_eq!(
        (&r["state"], &r["confirmed"]),
        (&json!("unconfirmed"), &json!(false))
    );
    let r = patch("0/0", json!({ "confirmed": true })).await;
    assert_eq!(r["state"], "omitted");
    let back = json!({ "id": id, "rows": [
        { "statement": 0, "position": 0, "reset": ["decision", "tags"] },
    ] });
    agent.call("edit_import_rows", back).await;
    let r = rows().await[0].clone();
    assert_eq!(
        (&r["state"], &r["decision"]),
        (&json!("unconfirmed"), &json!("add"))
    );
    assert_eq!(r["tags"], json!([]));

    // All or none, naming the row.
    let wrong = json!({ "id": id, "rows": [
        { "statement": 0, "position": 0, "tags": ["Lost"] },
        { "statement": 0, "position": 1, "decision": "add_separately" },
    ] });
    let e = agent.try_call("edit_import_rows", wrong).await.unwrap_err();
    assert_eq!(e, "statement 0 row 1: a new row can't be add_separately");
    assert_eq!(rows().await[0]["tags"], json!([]));
    let wrong =
        json!({ "id": id, "rows": [{ "statement": 0, "position": 0, "category": "Nope" }] });
    let e = agent.try_call("edit_import_rows", wrong).await.unwrap_err();
    assert!(
        e.starts_with("statement 0 row 0: no category named \"Nope\""),
        "{e}"
    );
    let wrong = json!({ "id": id, "rows": [{ "statement": 0, "position": 0, "confirmed": true }] });
    let e = agent.try_call("edit_import_rows", wrong).await.unwrap_err();
    assert!(e.contains("unknown field `confirmed`"), "{e}");

    // Another account, over the one Alex picked: a suggestion again.
    let args = json!({ "id": id, "account": "Alex Credit" });
    let import = agent.call("set_import_account", args).await;
    let statement = &import["statements"][0];
    assert_eq!(statement["account"], "Alex · Alex Credit");
    assert_eq!(statement["account_suggested"], true);
    assert_eq!(statement["state"], "unconfirmed");

    agent.call("discard_import", json!({ "id": id })).await;
    assert_eq!(h.send(&pool, "GET", &path, None).await.status, 404);
    let found = agent.call("search_transactions", json!({})).await;
    assert_eq!(found["items"], json!([]));
}

/// A transfer pair's rows share a choice, whoever makes it.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_pair_is_edited_together(pool: PgPool) {
    let h = H::new(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let mut ids = Vec::new();
    for (account, amount) in [(&h.alex_checking, "-30.00"), (&h.alex_credit, "30.00")] {
        let csv = format!("Date,Description,Amount\n2026-03-03,CARD PAYMENT,{amount}\n");
        let up = call(
            &pool,
            "POST",
            format!("/api/v1/imports?account_id={account}"),
        );
        let up = up.token(&h.t).bytes(csv).send().await;
        ids.push(up.id());
    }
    let row = async |id: &str| {
        let r = h
            .send(&pool, "GET", &format!("/api/v1/imports/{id}/rows"), None)
            .await;
        r.body["items"][0].clone()
    };
    assert_eq!(row(&ids[1]).await["status"], "transfer_pair");
    let omit =
        json!({ "id": ids[0], "rows": [{ "statement": 0, "position": 0, "decision": "omit" }] });
    agent.call("edit_import_rows", omit).await;
    for id in &ids {
        let r = row(id).await;
        assert_eq!(
            (&r["decision"], &r["state"]),
            (&json!("omit"), &json!("unconfirmed"))
        );
        assert_eq!(r["agent_edits"]["fields"], json!(["decision"]));
    }
    let path = format!("/api/v1/imports/{}", ids[1]);
    let etag = h.send(&pool, "GET", &path, None).await.etag();
    let r = call(&pool, "PATCH", format!("{path}/rows/0/0"))
        .token(&h.t)
        .if_match(&etag);
    let r = r.json(json!({ "decision": "omit" })).send().await;
    assert!(r.status.is_success(), "{}", r.body);
    for id in &ids {
        let r = row(id).await;
        assert_eq!(
            (&r["state"], &r["agent_edits"]),
            (&json!("omitted"), &Value::Null)
        );
    }
}

/// What an agent says changes no account: its file's number is only added
/// to one by a person.
#[sqlx::test(migrator = "store::MIGRATOR")]
async fn a_sent_file_changes_no_account(pool: PgPool) {
    let h = H::new(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    let ofx = ofx(CARD);
    let send = |content: &str, account: &str| json!({ "file_name": "a.ofx", "content": content, "account": account });
    let sent = agent.call("stage_import", send(&ofx, "Alex Credit")).await;
    assert_eq!(sent["statements"][0]["account"], "Alex · Alex Credit");
    let path = format!("/api/v1/accounts/{}", h.alex_credit);
    let account = h.send(&pool, "GET", &path, None).await;
    assert_eq!(account.body["numbers"], json!([]));

    // Once a person confirms it, the number is the account's, and the next
    // file can't be for another.
    let import = format!("/api/v1/imports/{}", sent["id"].as_str().unwrap());
    let etag = h.send(&pool, "GET", &import, None).await.etag();
    let r = call(&pool, "PATCH", format!("{import}/statements/0"))
        .token(&h.t)
        .if_match(&etag)
        .json(json!({ "confirmed": true }))
        .send()
        .await;
    assert!(r.status.is_success(), "{}", r.body);
    let account = h.send(&pool, "GET", &path, None).await;
    assert_eq!(account.body["numbers"][0]["last4"], "2222");
    let next = ofx.replace("-80.00", "-81.00");
    let e = agent
        .try_call("stage_import", send(&next, "Alex Checking"))
        .await
        .unwrap_err();
    assert!(e.contains("belongs to another account"), "{e}");

    let e = agent
        .try_call("stage_import", send("hello", "Alex Checking"))
        .await
        .unwrap_err();
    assert!(e.contains("not a format Exchequer reads"), "{e}");
    // The largest file still gets through, to be read or refused.
    let big = "\n".repeat(10 * 1024 * 1024);
    let e = agent
        .try_call("stage_import", send(&big, "Alex Checking"))
        .await
        .unwrap_err();
    assert_eq!(e, "the file is empty");
    let e = agent
        .try_call("stage_import", send(&format!("{big}\n"), "Alex Checking"))
        .await
        .unwrap_err();
    assert_eq!(e, "the file is over 10 MiB");
}

#[sqlx::test(migrator = "store::MIGRATOR")]
async fn mistakes_are_explained(pool: PgPool) {
    let (h, _) = household(&pool).await;
    let agent = Agent::new(&pool, &h.t).await;
    for (tool, args, why) in [
        (
            "search_transactions",
            json!({ "category": ["Shop"] }),
            "no category named \"Shop\"; similar: \"Shopping\"",
        ),
        (
            "search_transactions",
            json!({ "categories": ["Shopping"] }),
            "search_transactions takes no \"categories\"",
        ),
        (
            "search_transactions",
            json!({ "from": "2026-05-01", "to": "2026-04-01" }),
            "`from` is after `to`",
        ),
        (
            "get_transaction",
            json!({ "id": "00000000-0000-0000-0000-000000000000" }),
            "Not found",
        ),
        (
            "get_balances",
            json!({ "bucket": "month" }),
            "`from` and `bucket` go together",
        ),
        (
            "get_balances",
            json!({ "from": "2016-01-01", "date": "2026-01-01", "bucket": "month", "value_in": "USD" }),
            "that's over 60 periods to value: use a longer bucket or a later `from`",
        ),
    ] {
        assert_eq!(agent.try_call(tool, args).await.unwrap_err(), why);
    }
    assert!(
        agent
            .0
            .call_tool(CallToolRequestParams::new("delete_all"))
            .await
            .is_err()
    );
}
