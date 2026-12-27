//! The tools: what each takes, and the API calls that answer it.

use std::collections::BTreeSet;

use axum::http::Method;
use rmcp::model::{Tool, ToolAnnotations};
use rust_decimal::Decimal;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use time::Date;
use uuid::Uuid;

use super::api::{Api, Failed, Params};
use super::args::{
    BalancesOf, Checks, EditRow, EditRows, HistoryOf, ImportAccount, Imports, NewImport, Nothing,
    One, OneImport, Search, SettlementOf, Summary,
};
use super::names::{Names, Of};
use crate::imports::{MAX_FILE, RowField};

/// The most rows a summary answers with: past that an agent is better off
/// asking a narrower question.
const MAX_ROWS: usize = 1000;
/// The most dates balances are valued on in one call.
const MAX_VALUED: usize = 60;

const HOW_TO_READ: [&str; 9] = [
    "Dates are ISO 8601. Amounts are exact decimal strings, next to their commodity: a currency or a security.",
    "A transaction has one or more splits, or an `adjustment`. Each split moves a quantity from one side to the other. A side is one of the household's accounts or an outside counterparty; with neither, it's outside and unknown.",
    "A split's kind comes from its sides: expense (account to counterparty), income (counterparty to account), transfer (between accounts), conversion (between commodities).",
    "An `adjustment` sets or corrects one account's balance: an opening balance or a reconciliation with the bank. No money moved between two sides: its `amount` is positive when it adds to the account. The filter for them is kind: [\"adjustment\"].",
    "Added-up amounts (`matched`, `totals`, summaries, balances) are signed from the household's side: positive is money in, negative is money out or owed.",
    "Balance checks and opening balances are as the bank shows them: what's owed on a credit card or mortgage is positive.",
    "An expense's or income's purpose is the party the money was for; its category says what it was. Transfers and conversions have neither.",
    "Accounts that aren't liquid (investments, mortgages) are treated as outside: money into one is an expense, out of it is income.",
    "The settlement works out monthly what people and businesses owe the household, and the household them.",
];

// ------------------------------------------------------------- The list ----

fn tool<T: JsonSchema>(name: &'static str, title: &str, description: &'static str) -> Tool {
    // Inline: not every client follows references.
    let settings = SchemaSettings::draft2020_12().with(|s| s.inline_subschemas = true);
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    let mut schema = std::mem::take(schema.ensure_object());
    for noise in ["$schema", "title", "description"] {
        schema.remove(noise);
    }
    schema
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    schema.insert("additionalProperties".to_owned(), false.into());
    Tool::new(name, description, schema)
        .with_title(title)
        .with_annotations(
            ToolAnnotations::new()
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
}

/// A tool that changes what waits for a person to review. Asked twice, it
/// does it once.
fn writes(mut tool: Tool) -> Tool {
    if let Some(hints) = &mut tool.annotations {
        hints.read_only_hint = Some(false);
    }
    tool
}

/// One that throws some of it away.
fn discards(tool: Tool) -> Tool {
    let mut tool = writes(tool);
    if let Some(hints) = &mut tool.annotations {
        hints.destructive_hint = Some(true);
    }
    tool
}

/// Every tool, in the order an agent sees them.
pub fn list() -> Vec<Tool> {
    vec![
        tool::<Nothing>(
            "get_overview",
            "Overview",
            "What the household has: today's date, its parties (people, businesses, the household), \
             accounts with their owners, categories, tags and commodities, and how to read signs, \
             dates and amounts. Call it first: the other tools take these names. Counterparties \
             aren't listed; find them with search_transactions.",
        ),
        tool::<Search>(
            "search_transactions",
            "Search transactions",
            "Transactions matching the filters, newest first, with their splits or adjustment. `matched` is what \
             of each one counted, and `totals` adds that up over every page. For spending only, \
             pass kind: [\"expense\"].",
        ),
        tool::<One>(
            "get_transaction",
            "Transaction",
            "One transaction in full, with the bank rows it came from and what changed it recently.",
        ),
        tool::<Summary>(
            "summarize_transactions",
            "Income and spending",
            "Sums over the transactions matching the filters, grouped and split into periods. \
             Everything counts unless `kind` says otherwise: pass [\"expense\"] for spending, \
             [\"income\"] for income. Grouped by tag, a transaction counts once per tag.",
        ),
        tool::<BalancesOf>(
            "get_balances",
            "Balances",
            "What each account held on a day, or over time, per commodity, and optionally its \
             worth in one currency. Accounts at zero are left out.",
        ),
        tool::<Checks>(
            "get_balance_checks",
            "Balance checks",
            "Balances the bank reported, compared with the ledger's, newest first. `difference` is \
             the ledger's minus the bank's. Ask for one by ID for the likely causes.",
        ),
        tool::<SettlementOf>(
            "get_settlement",
            "Settlement",
            "Who owes whom for a month, and why: each party's claims, stipend, payments and what's \
             outstanding with every transaction counted, the month's parameters, and the \
             household's income and spending. A positive amount is owed by `child` to `parent`.",
        ),
        tool::<Imports>(
            "get_imports",
            "Imports in review",
            "Bank files uploaded and not yet committed, and how many rows of each need attention. \
             Ask for one by ID for those rows, with what was suggested for them. A row is \
             `incomplete` while something in `missing` isn't set; `unconfirmed` waits for a person \
             to confirm it, what you set (`agent_edits`) included.",
        ),
        writes(tool::<NewImport>(
            "stage_import",
            "Send a file to Imports",
            "Puts a bank file (OFX, QFX, QBO or CSV) in Imports, matched against what's already \
             recorded and with suggestions. A person reviews and commits it at `review_url`; until \
             then nothing is recorded. The answer is as from get_imports. A file already in \
             Imports isn't added again: `already_there` says so.",
        )),
        writes(tool::<EditRows>(
            "edit_import_rows",
            "Edit rows in Imports",
            "Changes rows of a file in Imports, whoever uploaded it: what they'll become when a \
             person commits it. Send every row you're changing in one call. The date and amount are \
             the bank's and can't be changed. The answer has the rows as they are now.",
        )),
        writes(tool::<ImportAccount>(
            "set_import_account",
            "Set a statement's account",
            "Says which account a statement of a file in Imports is for. Its rows are matched and \
             given suggestions again.",
        )),
        discards(tool::<OneImport>(
            "discard_import",
            "Discard a file in Imports",
            "Takes a file out of Imports, with everything set on its rows. Nothing recorded \
             changes. To bring it back, the file has to be sent again.",
        )),
        tool::<HistoryOf>(
            "get_history",
            "Recent changes",
            "What was imported, edited or deleted recently, newest first: when, by whom (`by`, or \
             `via` for `by` if something acted for them), and each thing before and after.",
        ),
    ]
}

/// Runs a tool; `None` if there's none by that name.
pub async fn call(api: &Api, name: &str, args: Value) -> Option<Result<Value, Failed>> {
    let tool = list().into_iter().find(|t| t.name == name)?;
    if let Err(e) = only_known(&tool, &args) {
        return Some(Err(e));
    }
    Some(match name {
        "get_overview" => overview(api).await,
        "search_transactions" => run(args, |a| search(api, a)).await,
        "get_transaction" => run(args, |a| transaction(api, a)).await,
        "summarize_transactions" => run(args, |a| summarize(api, a)).await,
        "get_balances" => run(args, |a| balances(api, a)).await,
        "get_balance_checks" => run(args, |a| checks(api, a)).await,
        "get_settlement" => run(args, |a| settlement(api, a)).await,
        "get_imports" => run(args, |a| imports(api, a)).await,
        "stage_import" => run(args, |a| stage(api, a)).await,
        "edit_import_rows" => run(args, |a| edit_rows(api, a)).await,
        "set_import_account" => run(args, |a| set_account(api, a)).await,
        "discard_import" => run(args, |a| discard(api, a)).await,
        "get_history" => run(args, |a| history(api, a)).await,
        _ => return None,
    })
}

/// A misspelled filter would otherwise widen the answer unnoticed.
fn only_known(tool: &Tool, args: &Value) -> Result<(), Failed> {
    let known = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object);
    let known = |k: &String| known.is_some_and(|p| p.contains_key(k));
    match args.as_object().and_then(|a| a.keys().find(|k| !known(k))) {
        Some(k) => Err(Failed::new(format!("{} takes no {k:?}", tool.name))),
        None => Ok(()),
    }
}

async fn run<T: DeserializeOwned, F: Future<Output = Result<Value, Failed>>>(
    args: Value,
    f: impl FnOnce(T) -> F,
) -> Result<Value, Failed> {
    match serde_json::from_value(args) {
        Ok(a) => f(a).await,
        Err(e) => Err(Failed::new(e.to_string())),
    }
}

// ------------------------------------------------------------- Each one ----

async fn overview(api: &Api) -> Result<Value, Failed> {
    let mut names = Names::load(api).await?;
    let mut take = |of| names.items.remove(&of).unwrap_or_default();
    let (accounts, parties) = (take(Of::Account), take(Of::Party));
    let (categories, tags) = (take(Of::Category), take(Of::Tag));
    let commodities = take(Of::Commodity);
    let without = |items: Vec<Value>, drop: &[&str]| -> Vec<Value> {
        items
            .into_iter()
            .map(|mut i| {
                if let Some(o) = i.as_object_mut() {
                    o.retain(|k, _| !drop.contains(&k.as_str()));
                }
                names.rewrite(i)
            })
            .collect()
    };
    let only = |items: Vec<Value>| -> Vec<Value> {
        items.into_iter().map(|mut i| i["name"].take()).collect()
    };
    let numbers = |mut a: Value| {
        let last4: Vec<Value> = a["numbers"]
            .as_array_mut()
            .map(|n| n.iter_mut().map(|n| n["last4"].take()).collect())
            .unwrap_or_default();
        a["numbers"] = last4.into();
        a
    };
    let accounts = accounts.into_iter().map(numbers).collect();
    Ok(json!({
        "today": api.today.to_string(),
        "how_to_read": HOW_TO_READ,
        "parties": without(parties, &["id"]),
        "accounts": without(accounts, &["id"]),
        "categories": only(categories),
        "tags": only(tags),
        "commodities": without(commodities, &["id"]),
    }))
}

async fn search(api: &Api, a: Search) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let f = a.filter;
    let none = |ids: Vec<Option<Uuid>>| -> Vec<String> {
        ids.into_iter()
            .map(|i| i.map_or("none".to_owned(), |i| i.to_string()))
            .collect()
    };
    let kinds: Vec<String> = f
        .kind
        .iter()
        .filter_map(|k| Some(json!(k).as_str()?.to_owned()))
        .collect();
    let params = a
        .page
        .params()
        .maybe("from", f.from)
        .maybe("to", f.to)
        .maybe("q", f.text)
        .each("account_id", &names.ids(Of::Account, &f.account)?)
        .each("owner_id", &names.ids(Of::Party, &f.owner)?)
        .each("tag_id", &names.ids(Of::Tag, &f.tag)?)
        .each("commodity_id", &names.ids(Of::Commodity, &f.commodity)?)
        .each(
            "category_id",
            &none(names.ids_or_none(Of::Category, &f.category)?),
        )
        .each(
            "counterparty_id",
            &none(names.ids_or_none(Of::Counterparty, &f.counterparty)?),
        )
        .each(
            "purpose_id",
            &none(names.ids_or_none(Of::Party, &f.purpose)?),
        )
        .each("kind", &kinds);
    Ok(names.rewrite(api.get("/transactions", params).await?))
}

async fn transaction(api: &Api, a: One) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let path = format!("/transactions/{}", a.id);
    let mut t = api.get(&path, Params::default()).await?;
    let rows = format!("{path}/imported-rows");
    t["bank_rows"] = api.get(&rows, Params::default()).await?;
    let edits = Params::default().with("entity_id", a.id).with("limit", 20);
    t["edits"] = changes(api.get("/history", edits).await?)["items"].take();
    Ok(names.rewrite(t))
}

async fn summarize(api: &Api, a: Summary) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let f = a.filter;
    // The query takes tags by name: this gets the case right.
    let tags: Vec<String> = names
        .ids(Of::Tag, &f.tag)?
        .into_iter()
        .filter_map(|id| names.label(id))
        .collect();
    let answer = api
        .post(
            "/query",
            &json!({
                "measure": "flow",
                "from": f.from,
                "to": f.to,
                "text": f.text,
                "bucket": a.bucket,
                "group_by": a.group_by,
                "account_ids": names.ids(Of::Account, &f.account)?,
                "owner_ids": names.ids(Of::Party, &f.owner)?,
                "category_ids": names.ids_or_none(Of::Category, &f.category)?,
                "counterparty_ids": names.ids_or_none(Of::Counterparty, &f.counterparty)?,
                "purpose_ids": names.ids_or_none(Of::Party, &f.purpose)?,
                "commodity_ids": names.ids(Of::Commodity, &f.commodity)?,
                "tags": tags,
                "kinds": f.kind,
            }),
        )
        .await?;
    few_enough(names.rewrite(answer))
}

fn few_enough(answer: Value) -> Result<Value, Failed> {
    match answer["rows"].as_array().map_or(0, Vec::len) {
        n if n > MAX_ROWS => Err(Failed::new(format!(
            "that's {n} rows, over {MAX_ROWS}: narrow the dates or filters, or group by less"
        ))),
        _ => Ok(answer),
    }
}

fn day(given: Option<&str>) -> Result<Option<Date>, Failed> {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    given
        .map(|g| {
            Date::parse(g, format).map_err(|_| Failed::new(format!("{g:?} isn't a YYYY-MM-DD day")))
        })
        .transpose()
}

async fn balances(api: &Api, a: BalancesOf) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let accounts = names.ids(Of::Account, &a.account)?;
    let date = day(a.date.as_deref())?.unwrap_or(api.today);
    let from = day(a.from.as_deref())?;
    let (from, bucket) = match (from, a.bucket) {
        (Some(f), Some(b)) if f <= date => (f, b),
        (Some(_), Some(_)) => return Err(Failed::new("`from` is after `date`")),
        (None, None) => {
            let v = valued(api, &names, date, &accounts, a.value_in.as_deref()).await?;
            return Ok(names.rewrite(v));
        }
        _ => return Err(Failed::new("`from` and `bucket` go together")),
    };
    if a.value_in.is_none() {
        let query = json!({
            "measure": "balance",
            "from": from,
            "to": date,
            "bucket": bucket,
            "group_by": ["account"],
            "account_ids": accounts,
        });
        return few_enough(names.rewrite(api.post("/query", &query).await?));
    }
    let bucket = ledger::query::Bucket::from(bucket);
    let mut start = bucket.start(from);
    let mut ends = Vec::new();
    while start <= date {
        let next = bucket.next(start);
        ends.push(next.previous_day().unwrap_or(date).min(date));
        if ends.len() > MAX_VALUED {
            return Err(Failed::new(format!(
                "that's over {MAX_VALUED} periods to value: use a longer bucket or a later `from`"
            )));
        }
        start = next;
    }
    let mut points = Vec::new();
    for end in ends {
        let v = valued(api, &names, end, &accounts, a.value_in.as_deref()).await?;
        points.push(names.rewrite(v));
    }
    Ok(json!({ "dates": points }))
}

/// The balances at the end of a day and, valued, their total.
async fn valued(
    api: &Api,
    names: &Names,
    date: Date,
    accounts: &[Uuid],
    value_in: Option<&str>,
) -> Result<Value, Failed> {
    // The report takes the commodity by its code.
    let value_in = value_in
        .map(|c| names.id(Of::Commodity, c))
        .transpose()?
        .and_then(|id| names.label(id));
    let params = Params::default()
        .with("date", date)
        .maybe("value_in", value_in.as_ref());
    let mut v = api.get("/reports/balances", params).await?;
    let wanted: Vec<String> = accounts.iter().map(Uuid::to_string).collect();
    let Some(rows) = v["balances"].as_array_mut() else {
        return Ok(v);
    };
    if !wanted.is_empty() {
        rows.retain(|b| wanted.iter().any(|w| b["account_id"] == w.as_str()));
    }
    if value_in.is_some() {
        let mut total = Decimal::ZERO;
        let mut unvalued = 0;
        for b in rows {
            let value = b["value"].as_str().and_then(|v| v.parse::<Decimal>().ok());
            match value.and_then(|v| total.checked_add(v)) {
                Some(sum) => total = sum,
                None => unvalued += 1,
            }
        }
        v["total"] = total.to_string().into();
        // Balances no price could value, missing from the total.
        v["without_value"] = unvalued.into();
    }
    Ok(v)
}

/// The transactions named by `transaction_id` anywhere in `v`.
fn mentioned(v: &Value, found: &mut BTreeSet<String>) {
    match v {
        Value::Array(items) => items.iter().for_each(|i| mentioned(i, found)),
        Value::Object(o) => {
            for (k, v) in o {
                match v.as_str() {
                    Some(id) if k == "transaction_id" => {
                        found.insert(id.to_owned());
                    }
                    _ => mentioned(v, found),
                }
            }
        }
        _ => {}
    }
}

/// Those transactions, a page's worth at a time.
async fn those(api: &Api, v: &Value) -> Result<Vec<Value>, Failed> {
    let mut ids = BTreeSet::new();
    mentioned(v, &mut ids);
    let ids: Vec<String> = ids.into_iter().collect();
    let mut found = Vec::new();
    for some in ids.chunks(200) {
        let params = Params::default().with("limit", 200).each("id", some);
        if let Value::Array(items) = api.get("/transactions", params).await?["items"].take() {
            found.extend(items);
        }
    }
    Ok(found)
}

async fn checks(api: &Api, a: Checks) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    if let Some(id) = a.id {
        let path = format!("/balance-checks/{id}");
        let mut check = api.get(&path, Params::default()).await?;
        check["transactions"] = those(api, &check).await?.into();
        return Ok(names.rewrite(check));
    }
    let account = a.account.map(|g| names.id(Of::Account, &g)).transpose()?;
    let params = a
        .page
        .params()
        .maybe("account_id", account)
        .maybe("open", a.open);
    Ok(names.rewrite(api.get("/balance-checks", params).await?))
}

async fn settlement(api: &Api, a: SettlementOf) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let month = a
        .month
        .unwrap_or_else(|| ledger::Month::of(api.today).to_string());
    let party = a.party.map(|p| names.id(Of::Party, &p)).transpose()?;
    let path = format!("/settlements/{month}");
    let mut parameters = api.get(&path, Params::default()).await?;
    let mut statement = api
        .get(&format!("{path}/statement"), Params::default())
        .await?;
    let household = api
        .get(
            &format!("/reports/household-pool/{month}"),
            Params::default(),
        )
        .await?;
    if let (Some(p), Some(edges)) = (party, statement["edges"].as_array_mut()) {
        let p = p.to_string();
        edges.retain(|e| e["child_id"] == p.as_str() || e["parent_id"] == p.as_str());
    }
    // A line is a split: say what it was.
    let transactions = those(api, &statement).await?;
    let edges = statement["edges"].as_array_mut().into_iter().flatten();
    for line in edges.flat_map(|e| e["lines"].as_array_mut().into_iter().flatten()) {
        if let Some(t) = transactions
            .iter()
            .find(|t| t["id"] == line["transaction_id"])
        {
            line["description"] = t["description"].clone();
        }
    }
    if let Some(p) = parameters.as_object_mut() {
        p.retain(|k, _| !matches!(k.as_str(), "month" | "closed"));
    }
    statement["parameters"] = parameters;
    statement["household"] = household;
    Ok(names.rewrite(statement))
}

async fn imports(api: &Api, a: Imports) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let Some(id) = a.id else {
        return Ok(names.rewrite(api.get("/imports", a.page.params()).await?));
    };
    let path = format!("/imports/{id}");
    let mut import = api.get(&path, Params::default()).await?;
    // The API pages over every row: read on until enough need attention.
    let needs =
        |r: &Value| a.all_rows || matches!(r["state"].as_str(), Some("incomplete" | "unconfirmed"));
    let wanted = usize::try_from(a.page.limit()).unwrap_or(usize::MAX);
    let mut rows: Vec<Value> = Vec::new();
    let mut cursor = a.page.cursor;
    loop {
        let params = Params::default()
            .with("limit", wanted)
            .maybe("cursor", cursor.as_ref());
        let mut page = api.get(&format!("{path}/rows"), params).await?;
        if let Value::Array(items) = page["items"].take() {
            rows.extend(items.into_iter().filter(needs));
        }
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() || rows.len() >= wanted {
            break;
        }
    }
    import["rows"] = rows.into();
    review_url(api, &mut import);
    if let Some(c) = cursor {
        import["next_cursor"] = c.into();
    }
    Ok(names.rewrite(import))
}

async fn stage(api: &Api, a: NewImport) -> Result<Value, Failed> {
    if a.content.len() > MAX_FILE {
        let most = MAX_FILE / (1024 * 1024);
        return Err(Failed::new(format!("the file is over {most} MiB")));
    }
    let names = Names::load(api).await?;
    let account = a.account.map(|g| names.id(Of::Account, &g)).transpose()?;
    let sha256 = crate::auth::hex(&Sha256::digest(a.content.as_bytes()));
    let same = |i: &Value| i["file_sha256"] == sha256.as_str();
    let there = api.all("/imports").await?.into_iter().find(same);
    let already = there.is_some();
    let mut import = match there {
        Some(i) => i,
        None => {
            let params = Params::default()
                .with("file_name", a.file_name)
                .maybe("account_id", account);
            api.upload("/imports", params, a.content).await?
        }
    };
    if already {
        import["already_there"] = true.into();
    }
    review_url(api, &mut import);
    Ok(names.rewrite(import))
}

/// Where a person reviews an import.
fn review_url(api: &Api, import: &mut Value) {
    if let (Some(agents), Some(id)) = (&api.agents, import["id"].as_str()) {
        import["review_url"] = agents.page(&format!("/imports/{id}")).into();
    }
}

async fn edit_rows(api: &Api, a: EditRows) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let path = format!("/imports/{}", a.id);
    let rows_path = format!("{path}/rows");
    let at: BTreeSet<(i64, i64)> = a
        .rows
        .iter()
        .map(|r| (r.statement.into(), r.position.into()))
        .collect();
    let rows: Vec<Value> = a
        .rows
        .into_iter()
        .map(|r| {
            let (statement, position) = (r.statement, r.position);
            let set = row_update(&names, r).map_err(|e| {
                Failed::new(format!("statement {statement} row {position}: {}", e.0))
            })?;
            Ok(json!({ "statement": statement, "position": position, "set": set }))
        })
        .collect::<Result<_, Failed>>()?;
    let body = json!({ "rows": rows });
    let mut import = api
        .change(Method::PATCH, &path, &rows_path, Some(&body))
        .await?;
    let edited = |r: &Value| match (r["statement"].as_i64(), r["position"].as_i64()) {
        (Some(s), Some(p)) => at.contains(&(s, p)),
        _ => false,
    };
    let mut rows = api.all(&rows_path).await?;
    rows.retain(edited);
    import["rows"] = rows.into();
    review_url(api, &mut import);
    Ok(names.rewrite(import))
}

/// A row's edit as the API takes it.
fn row_update(names: &Names, r: EditRow) -> Result<Value, Failed> {
    let mut out = Map::new();
    let mut set = |k: &str, v: Value| out.insert(k.to_owned(), v);
    if let Some(d) = r.decision {
        set("decision", json!(d));
    }
    if let Some(d) = r.description {
        set("set_description", d.into());
    }
    if let Some(tags) = r.tags {
        set("tags", json!(names.tags(&tags)));
    }
    for (k, v) in sides(
        names,
        r.counterparty.as_deref(),
        r.transfer_account.as_deref(),
        r.category.as_deref(),
        r.purpose.as_deref(),
    )? {
        set(k, v);
    }
    if let Some(parts) = r.splits {
        let mut splits = Vec::new();
        for p in parts {
            let mut one: Map<String, Value> = sides(
                names,
                p.counterparty.as_deref(),
                p.transfer_account.as_deref(),
                p.category.as_deref(),
                p.purpose.as_deref(),
            )?
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
            one.insert("amount".to_owned(), p.amount.into());
            one.insert("description".to_owned(), json!(p.description));
            splits.push(Value::Object(one));
        }
        set("splits", splits.into());
    }
    let mut revert = Vec::new();
    for f in r.reset {
        let (key, unset) = match f {
            RowField::Decision => ("decision", Value::Null),
            RowField::Description => ("set_description", Value::Null),
            RowField::Tags => ("tags", json!([])),
            RowField::Splits => ("splits", Value::Null),
            RowField::Counterparty | RowField::Category | RowField::Purpose => {
                revert.push(f);
                continue;
            }
        };
        if out.insert(key.to_owned(), unset).is_some() {
            return Err(Failed::new(format!("{key}: set and reset at once")));
        }
    }
    if !revert.is_empty() {
        out.insert("revert".to_owned(), json!(revert));
    }
    Ok(Value::Object(out))
}

/// The labels given by name, as the API's fields.
fn sides(
    names: &Names,
    counterparty: Option<&str>,
    transfer_account: Option<&str>,
    category: Option<&str>,
    purpose: Option<&str>,
) -> Result<Vec<(&'static str, Value)>, Failed> {
    let mut out = Vec::new();
    if let Some(c) = counterparty {
        let id = match c.trim() {
            "none" => None,
            c => Some(names.id(Of::Counterparty, c)?),
        };
        out.push(("counterparty_id", json!(id)));
    }
    for (key, of, given) in [
        ("transfer_account_id", Of::Account, transfer_account),
        ("category_id", Of::Category, category),
        ("purpose_id", Of::Party, purpose),
    ] {
        if let Some(g) = given {
            out.push((key, json!(names.id(of, g)?)));
        }
    }
    Ok(out)
}

async fn set_account(api: &Api, a: ImportAccount) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let account = names.id(Of::Account, &a.account)?;
    let path = format!("/imports/{}", a.id);
    let statement = format!("{path}/statements/{}", a.statement);
    let body = json!({ "account_id": account });
    let mut import = api
        .change(Method::PATCH, &path, &statement, Some(&body))
        .await?;
    review_url(api, &mut import);
    Ok(names.rewrite(import))
}

async fn discard(api: &Api, a: OneImport) -> Result<Value, Failed> {
    let path = format!("/imports/{}", a.id);
    api.change(Method::DELETE, &path, &path, None).await?;
    Ok(json!({ "discarded": a.id }))
}

async fn history(api: &Api, a: HistoryOf) -> Result<Value, Failed> {
    let names = Names::load(api).await?;
    let params = a.page.params().maybe("entity_id", a.transaction);
    Ok(names.rewrite(changes(api.get("/history", params).await?)))
}

/// The history less who can sign in, which isn't the agent's business.
fn changes(mut page: Value) -> Value {
    if let Some(items) = page["items"].as_array_mut() {
        for op in items.iter_mut() {
            if let Some(changes) = op["changes"].as_array_mut() {
                changes.retain(|c| {
                    !matches!(
                        c["entity"].as_str(),
                        Some("user" | "passkey" | "invite" | "token")
                    )
                });
            }
        }
        items.retain(|op| op["changes"].as_array().is_some_and(|c| !c.is_empty()));
    }
    page
}
