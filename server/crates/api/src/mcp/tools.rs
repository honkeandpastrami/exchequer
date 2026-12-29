//! The tools: what each takes, and the API calls that answer it.

use std::collections::BTreeSet;

use rmcp::model::{Tool, ToolAnnotations};
use rust_decimal::Decimal;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use time::Date;
use uuid::Uuid;

use super::api::{Api, Failed, Params};
use super::args::{
    BalancesOf, Checks, EditSet, HistoryOf, NewSet, Nothing, One, OneSet, RecurringOf, Search,
    Sets, SettlementOf, Summary,
};
use super::names::{Names, Of};
use super::staging;

/// The most rows a summary answers with: past that an agent is better off
/// asking a narrower question.
const MAX_ROWS: usize = 1000;
/// The most dates balances are valued on in one call.
const MAX_VALUED: usize = 60;

const HOW_TO_READ: [&str; 10] = [
    "Dates are ISO 8601. Amounts are exact decimal strings, next to their commodity: a currency or a security.",
    "A transaction has one or more splits, or an `adjustment`. Each split moves a quantity from one side to the other. A side is one of the household's accounts or an outside counterparty; with neither, it's outside and unknown.",
    "A split's kind comes from its sides: expense (account to counterparty), income (counterparty to account), transfer (between accounts), conversion (between commodities).",
    "An `adjustment` sets or corrects one account's balance: an opening balance or a reconciliation with the bank. No money moved between two sides: its `amount` is positive when it adds to the account. The filter for them is kind: [\"adjustment\"].",
    "Added-up amounts (`matched`, `totals`, summaries, balances) are signed from the household's side: positive is money in, negative is money out or owed.",
    "Balance checks and opening balances are as the bank shows them: what's owed on a credit card or mortgage is positive.",
    "An expense's or income's purpose is the party the money was for; its category says what it was. Transfers and conversions have neither.",
    "Something recurring is an expense or income expected again and again (rent, a salary). Splits pay it: a split's `recurring` says which it pays, if any.",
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
        tool::<RecurringOf>(
            "get_recurring",
            "Recurring expenses and income",
            "What's expected to be paid or received again and again, each with its due dates: what \
             was expected and what was paid. A due date that's `unknown` has passed, but its \
             account has no transactions that recent yet. With `from` and `to`, past or future: \
             income and expenses by period, `expected`, `recurring` and `other`, all positive, and \
             the due dates in it.",
        ),
        tool::<SettlementOf>(
            "get_settlement",
            "Settlement",
            "Who owes whom for a month, and why: each party's claims, stipend, payments and what's \
             outstanding with every transaction counted, the month's parameters, and the \
             household's income and spending. A positive amount is owed by `child` to `parent`.",
        ),
        tool::<Sets>(
            "get_staging",
            "Staged changes",
            "Sets of changes waiting for a person to commit them, a bank file's rows among them, \
             and how much of each needs attention. Ask for one by ID for its `changes`, each with \
             the thing `before` and `after`, and its file's `rows` that need attention, with what \
             was suggested for them. What's `incomplete` has a `problem`, or something `missing`; \
             `unconfirmed` waits for a person to confirm it, what you set included.",
        ),
        writes(tool::<NewSet>(
            "start_staging",
            "Start a set of changes",
            "Starts a set of changes, empty or with a bank file (OFX, QFX, QBO or CSV), whose rows \
             are matched against the books and given suggestions. The answer is as from \
             get_staging; a person reviews and commits the set at `review_url`. A file that's \
             already staged isn't added again: `already_there` says so.",
        )),
        writes(tool::<EditSet>(
            "change_staging",
            "Change a set",
            "Stages changes to anything in the books, or edits a set, whoever started it. Send \
             everything you're changing in one call: a set holds up to 500 changes besides its \
             file's rows. Everything is checked against the books' rules now. The answer has what \
             you changed as it is now.",
        )),
        discards(tool::<OneSet>(
            "discard_staging",
            "Discard a set",
            "Throws a set away, with everything staged in it. Nothing in the books changes.",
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
        "get_recurring" => run(args, |a| recurring(api, a)).await,
        "get_settlement" => run(args, |a| settlement(api, a)).await,
        "get_staging" => run(args, |a| staging::get(api, a)).await,
        "start_staging" => run(args, |a| staging::start(api, a)).await,
        "change_staging" => run(args, |a| staging::edit(api, a)).await,
        "discard_staging" => run(args, |a| staging::discard(api, a)).await,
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
        .each(
            "recurring_id",
            &none(names.ids_or_none(Of::Recurring, &f.recurring)?),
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
                "recurring_ids": names.ids_or_none(Of::Recurring, &f.recurring)?,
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

async fn recurring(api: &Api, a: RecurringOf) -> Result<Value, Failed> {
    let mut names = Names::load(api).await?;
    if let Some(given) = a.recurring {
        let id = names.id(Of::Recurring, &given)?;
        let path = format!("/recurring/{id}");
        return Ok(names.rewrite(api.get(&path, Params::default()).await?));
    }
    match (a.from, a.to) {
        (Some(from), Some(to)) => {
            let bucket = a.bucket.map(|b| json!(b));
            let params = Params::default()
                .with("from", from)
                .with("to", to)
                .maybe("bucket", bucket.as_ref().and_then(Value::as_str));
            Ok(names.rewrite(api.get("/reports/recurring", params).await?))
        }
        (None, None) if a.bucket.is_none() => {
            let items = names.items.remove(&Of::Recurring).unwrap_or_default();
            Ok(json!({ "items": names.rewrite(items.into()) }))
        }
        _ => Err(Failed::new("a report needs `from` and `to`")),
    }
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
    if let (Some(p), Some(parties)) = (party, statement["parties"].as_array_mut()) {
        let p = p.to_string();
        parties.retain(|s| s["party_id"] == p.as_str());
    }
    // A line is a split: say what it was.
    let transactions = those(api, &statement).await?;
    let parties = statement["parties"].as_array_mut().into_iter().flatten();
    for line in parties.flat_map(|s| s["lines"].as_array_mut().into_iter().flatten()) {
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
