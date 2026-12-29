//! The tools that stage changes.

use std::collections::BTreeSet;

use axum::http::Method;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::api::{Api, Failed, Params};
use super::args::{
    AccountChange, CheckChange, CommodityChange, Do, EditRow, EditSet, NameChange, NewSet, OneSet,
    PartyChange, PriceChange, RecurringChange, Resettable, Sets, SettlementChange, SplitOf,
    TransactionChange,
};
use super::names::{Names, Of};
use crate::staging::MAX_FILE;

const CURRENCY: &str = "USD";

pub async fn get(api: &Api, a: Sets) -> Result<Value, Failed> {
    let mut names = Names::load(api).await?;
    let Some(id) = a.id else {
        return Ok(names.rewrite(api.get("/staging", a.page.params()).await?));
    };
    let path = format!("/staging/{id}");
    let mut set = api.get(&path, Params::default()).await?;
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
    set["changes"] = staged(api, &path, &mut names).await?.into();
    set["rows"] = rows.into();
    review_url(api, &mut set);
    if let Some(c) = cursor {
        set["next_cursor"] = c.into();
    }
    Ok(names.rewrite(set))
}

/// A set's changes, whose names are known from here on.
async fn staged(api: &Api, set: &str, names: &mut Names) -> Result<Vec<Value>, Failed> {
    let mut found = api
        .get(&format!("{set}/changes"), Params::default())
        .await?;
    let mut changes = found.as_array_mut().map(std::mem::take).unwrap_or_default();
    // An owner's name is part of an account's.
    changes.sort_by_key(|c| c["entity"] != "party");
    for c in &mut changes {
        if let Some(of) = c["entity"].as_str().and_then(Of::entity)
            && c["after"].is_object()
        {
            names.stage(of, c["after"].clone());
        }
        // `before` and `after` say it.
        if let Some(o) = c.as_object_mut() {
            o.remove("set");
        }
    }
    Ok(changes)
}

pub async fn start(api: &Api, a: NewSet) -> Result<Value, Failed> {
    let Some(file) = a.file else {
        let title = a.title.ok_or_else(|| Failed::new("title: what it's for"))?;
        let mut set = api.post("/staging", &json!({ "title": title })).await?;
        review_url(api, &mut set);
        return Ok(set);
    };
    if file.content.len() > MAX_FILE {
        let most = MAX_FILE / (1024 * 1024);
        return Err(Failed::new(format!("the file is over {most} MiB")));
    }
    let names = Names::load(api).await?;
    let account = file
        .account
        .map(|g| names.id(Of::Account, &g))
        .transpose()?;
    let sha256 = crate::auth::hex(&Sha256::digest(file.content.as_bytes()));
    let same = |i: &Value| i["file_sha256"] == sha256.as_str();
    let there = api.all("/staging").await?.into_iter().find(same);
    let already = there.is_some();
    let mut set = match there {
        Some(i) => i,
        None => {
            let params = Params::default()
                .with("file_name", file.name)
                .maybe("account_id", account);
            let sent = api.upload("/staging/files", params, file.content).await?;
            match (a.title, sent["id"].as_str()) {
                (Some(title), Some(id)) => {
                    let path = format!("/staging/{id}");
                    let body = json!({ "title": title });
                    api.change(Method::PATCH, &path, &path, Some(&body)).await?
                }
                _ => sent,
            }
        }
    };
    if already {
        set["already_there"] = true.into();
    }
    review_url(api, &mut set);
    Ok(names.rewrite(set))
}

/// Where a person reviews a set.
fn review_url(api: &Api, set: &mut Value) {
    if let (Some(agents), Some(id)) = (&api.agents, set["id"].as_str()) {
        set["review_url"] = agents.page(&format!("/staging/{id}")).into();
    }
}

pub async fn discard(api: &Api, a: OneSet) -> Result<Value, Failed> {
    let path = format!("/staging/{}", a.id);
    api.change(Method::DELETE, &path, &path, None).await?;
    Ok(json!({ "discarded": a.id }))
}

pub async fn edit(api: &Api, a: EditSet) -> Result<Value, Failed> {
    let mut names = Names::load(api).await?;
    let path = format!("/staging/{}", a.id);
    staged(api, &path, &mut names).await?;
    let mut body = Map::new();
    if let Some(t) = a.title {
        body.insert("title".to_owned(), t.into());
    }

    let mut changes = Changes {
        names,
        out: Vec::new(),
    };
    for c in a.parties {
        changes.party(c)?;
    }
    for c in a.commodities {
        changes.commodity(c)?;
    }
    for c in a.accounts {
        changes.account(c)?;
    }
    for (of, all) in [
        (Of::Category, a.categories),
        (Of::Counterparty, a.counterparties),
        (Of::Tag, a.tags),
    ] {
        for c in all {
            changes.named(of, c)?;
        }
    }
    for c in a.recurring {
        changes.recurring(c)?;
    }
    for c in a.transactions {
        changes.transaction(c)?;
    }
    for c in a.prices {
        changes.price(api, &path, c).await?;
    }
    for c in a.balance_checks {
        changes.check(c)?;
    }
    for c in a.settlements {
        changes.settlement(c)?;
    }
    let Changes { mut names, out } = changes;
    let key = |c: &Value| (c["entity"].to_string(), c["id"].to_string());
    let touched: BTreeSet<_> = out.iter().map(key).collect();
    body.insert("changes".to_owned(), out.into());

    let statements = a
        .statements
        .iter()
        .map(|s| {
            let account = names.id(Of::Account, &s.account)?;
            Ok(json!({ "position": s.statement, "set": { "account_id": account } }))
        })
        .collect::<Result<Vec<_>, Failed>>()?;
    body.insert("statements".to_owned(), statements.into());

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
    body.insert("rows".to_owned(), rows.into());

    let mut set = api
        .change(Method::PATCH, &path, &path, Some(&Value::Object(body)))
        .await?;
    if !touched.is_empty() {
        let mut now = staged(api, &path, &mut names).await?;
        now.retain(|c| touched.contains(&key(c)));
        set["changes"] = now.into();
    }
    if !at.is_empty() {
        let mut rows = api.all(&format!("{path}/rows")).await?;
        rows.retain(|r| {
            matches!((r["statement"].as_i64(), r["position"].as_i64()),
                     (Some(s), Some(p)) if at.contains(&(s, p)))
        });
        set["rows"] = rows.into();
    }
    review_url(api, &mut set);
    Ok(names.rewrite(set))
}

/// Changes as the API takes them, and the names known so far, those they
/// create included.
struct Changes {
    names: Names,
    out: Vec<Value>,
}

/// The fields given.
fn given(fields: Vec<(&str, Option<Value>)>) -> Value {
    let given = fields.into_iter();
    let given = given.filter_map(|(k, v)| Some((k.to_owned(), v?)));
    Value::Object(given.collect())
}

fn needed<T>(what: &str, v: Option<T>) -> Result<T, Failed> {
    v.ok_or_else(|| Failed::new(format!("{what}: needed")))
}

impl Changes {
    fn push(&mut self, entity: &str, id: Uuid, action: Do, set: &Value) {
        let mut c = json!({ "entity": entity, "id": id, "action": action });
        if matches!(action, Do::Create | Do::Update) {
            c["set"] = set.clone();
        }
        self.out.push(c);
    }

    /// Stages something with a name: `set` as a request takes it.
    fn put(&mut self, of: Of, name: &str, action: Do, mut set: Value) -> Result<(), Failed> {
        let id = if action == Do::Create {
            let id = Uuid::now_v7();
            let mut item = set.clone();
            item["id"] = json!(id);
            self.names.stage(of, item);
            id
        } else {
            self.names.id(of, name)?
        };
        if !matches!(action, Do::Create | Do::Update) {
            set = Value::Null;
        }
        self.push(of.word(), id, action, &set);
        Ok(())
    }

    fn named(&mut self, of: Of, c: NameChange) -> Result<(), Failed> {
        let set = match c.action {
            Do::Create => json!({ "name": c.name }),
            _ => given(vec![("name", c.new_name.map(Value::from))]),
        };
        self.put(of, &c.name, c.action, set)
    }

    fn party(&mut self, c: PartyChange) -> Result<(), Failed> {
        let set = match c.action {
            Do::Create => json!({ "name": c.name, "kind": needed("kind", c.kind)? }),
            _ => given(vec![("name", c.new_name.map(Value::from))]),
        };
        self.put(Of::Party, &c.name, c.action, set)
    }

    fn commodity(&mut self, c: CommodityChange) -> Result<(), Failed> {
        let code = match c.action {
            Do::Create => Some(c.code.clone()),
            _ => c.new_code,
        };
        let set = given(vec![
            ("code", code.map(Value::from)),
            ("kind", c.kind.map(Value::from)),
            ("precision", c.precision.map(Value::from)),
        ]);
        self.put(Of::Commodity, &c.code, c.action, set)
    }

    fn commodity_id(&self, given: Option<&str>) -> Result<Uuid, Failed> {
        self.names.id(Of::Commodity, given.unwrap_or(CURRENCY))
    }

    fn account(&mut self, c: AccountChange) -> Result<(), Failed> {
        let limit = c
            .credit_limit
            .map(|l| {
                let commodity = self.commodity_id(l.commodity.as_deref())?;
                Ok::<_, Failed>(json!({ "commodity_id": commodity, "quantity": l.amount }))
            })
            .transpose()?;
        let openings = c
            .opening_balances
            .map(|all| {
                all.into_iter()
                    .map(|o| {
                        let commodity = self.commodity_id(o.commodity.as_deref())?;
                        Ok(json!({
                            "commodity_id": commodity, "date": o.date, "amount": o.amount,
                        }))
                    })
                    .collect::<Result<Value, Failed>>()
            })
            .transpose()?;
        let creates = c.action == Do::Create;
        let owner = match c.owner {
            Some(o) if creates => Some(json!(self.names.id(Of::Party, &o)?)),
            Some(_) => return Err(Failed::new("owner: an account keeps its owner")),
            None if creates => return Err(Failed::new("owner: needed")),
            None => None,
        };
        let name = if creates {
            Some(c.account.clone())
        } else {
            c.new_name
        };
        let set = given(vec![
            ("name", name.map(Value::from)),
            ("owner_id", owner),
            ("kind", c.kind.map(Value::from)),
            ("liquid", c.liquid.map(Value::from)),
            ("archived", c.archived.map(Value::from)),
            ("credit_limit", limit),
            ("opening_balances", openings),
        ]);
        self.put(Of::Account, &c.account, c.action, set)
    }

    fn recurring(&mut self, c: RecurringChange) -> Result<(), Failed> {
        let creates = c.action == Do::Create;
        let new = |what: &str, v: Option<Value>| match v {
            Some(_) if !creates => Err(Failed::new(format!("{what}: only with `create`"))),
            None if creates => Err(Failed::new(format!("{what}: needed"))),
            v => Ok(v),
        };
        let clearable = |of: Of, given: Option<String>| {
            given
                .map(|g| match g.trim() {
                    "none" => Ok(Value::Null),
                    g => self.names.id(of, g).map(|i| json!(i)),
                })
                .transpose()
        };
        let commodity = match c.commodity {
            None if !creates => None,
            given => Some(json!(self.commodity_id(given.as_deref())?)),
        };
        let past = c.match_past.or(creates.then_some(true));
        let set = given(vec![
            (
                "name",
                if creates {
                    Some(c.name.clone().into())
                } else {
                    c.new_name.map(Value::from)
                },
            ),
            ("kind", new("kind", c.kind.map(Value::from))?),
            ("commodity_id", new("commodity", commodity)?),
            ("amount", c.amount.map(Value::from)),
            ("every", c.every.or(creates.then_some(1)).map(Value::from)),
            ("unit", c.unit.map(Value::from)),
            ("first_due", c.first_due.map(Value::from)),
            (
                "ends",
                c.ends.map(|e| match e.trim() {
                    "none" => Value::Null,
                    e => e.into(),
                }),
            ),
            (
                "counterparty_id",
                clearable(Of::Counterparty, c.counterparty)?,
            ),
            ("category_id", clearable(Of::Category, c.category)?),
            ("purpose_id", clearable(Of::Party, c.purpose)?),
            ("match_past", past.map(Value::from)),
        ]);
        self.put(Of::Recurring, &c.name, c.action, set)
    }

    fn transaction(&mut self, c: TransactionChange) -> Result<(), Failed> {
        let id = one_of(c.action, c.id)?;
        let splits = c
            .splits
            .map(|all| {
                all.into_iter()
                    .map(|s| self.split(s))
                    .collect::<Result<Value, Failed>>()
            })
            .transpose()?;
        let notes = c.notes.map(|n| match n.trim() {
            "" => Value::Null,
            n => n.into(),
        });
        let set = given(vec![
            ("date", c.date.map(Value::from)),
            ("description", c.description.map(Value::from)),
            ("notes", notes),
            ("tags", c.tags.map(|t| json!(self.names.tags(&t)))),
            ("splits", splits),
        ]);
        self.push("transaction", id, c.action, &set);
        Ok(())
    }

    fn split(&self, s: SplitOf) -> Result<Value, Failed> {
        let names = &self.names;
        let id = |of: Of, given: Option<String>| given.map(|g| names.id(of, &g)).transpose();
        let commodity = self.commodity_id(s.commodity.as_deref())?;
        let arrives = match &s.to_commodity {
            Some(c) => names.id(Of::Commodity, c)?,
            None => commodity,
        };
        let from = json!({
            "account_id": id(Of::Account, s.from_account)?,
            "counterparty_id": id(Of::Counterparty, s.from_counterparty)?,
            "commodity_id": commodity,
            "quantity": s.amount,
        });
        let to = json!({
            "account_id": id(Of::Account, s.to_account)?,
            "counterparty_id": id(Of::Counterparty, s.to_counterparty)?,
            "commodity_id": arrives,
            "quantity": s.to_amount.unwrap_or(s.amount),
        });
        Ok(given(vec![
            ("from", Some(from)),
            ("to", Some(to)),
            (
                "category_id",
                id(Of::Category, s.category)?.map(|i| json!(i)),
            ),
            ("purpose_id", id(Of::Party, s.purpose)?.map(|i| json!(i))),
            (
                "recurring_id",
                id(Of::Recurring, s.recurring)?.map(|i| json!(i)),
            ),
            ("description", s.description.map(Value::from)),
            ("settles", s.settles.map(Value::from)),
        ]))
    }

    async fn price(&mut self, api: &Api, set: &str, c: PriceChange) -> Result<(), Failed> {
        let base = self.names.id(Of::Commodity, &c.base)?;
        let quote = self.names.id(Of::Commodity, &c.quote)?;
        let (id, set) = if c.action == Do::Create {
            let rate = needed("rate", c.rate)?;
            let set = json!({ "base_id": base, "quote_id": quote, "date": c.date, "rate": rate });
            (Uuid::now_v7(), set)
        } else {
            // Those in the books, then those only staged.
            let last = Uuid::max();
            let params = Params::default()
                .with("commodity_id", base)
                .with("cursor", format!("{}_{last}", c.date))
                .with("limit", 500);
            let mut found = api.get("/prices", params).await?["items"].take();
            let mut found = found.as_array_mut().map(std::mem::take).unwrap_or_default();
            let mut names = Names::empty();
            for s in staged(api, set, &mut names).await? {
                if s["entity"] == "price" {
                    found.push(s["after"].clone());
                }
            }
            let is = |p: &&Value| {
                p["base_id"] == json!(base)
                    && p["quote_id"] == json!(quote)
                    && p["date"] == c.date.as_str()
            };
            let id = found.iter().find(is).and_then(|p| p["id"].as_str());
            let id = id.and_then(|i| Uuid::try_parse(i).ok());
            let id = id.ok_or_else(|| Failed::new("no such price that day"))?;
            (id, given(vec![("rate", c.rate.map(Value::from))]))
        };
        self.push("price", id, c.action, &set);
        Ok(())
    }

    fn check(&mut self, c: CheckChange) -> Result<(), Failed> {
        let id = one_of(c.action, c.id)?;
        let creates = c.action == Do::Create;
        let account = match c.account {
            Some(a) => Some(json!(self.names.id(Of::Account, &a)?)),
            None if creates => return Err(Failed::new("account: needed")),
            None => None,
        };
        let commodity = match c.commodity {
            Some(k) => Some(json!(self.names.id(Of::Commodity, &k)?)),
            None => None,
        };
        let set = given(vec![
            ("account_id", account),
            ("commodity_id", commodity),
            ("date", c.date.map(Value::from)),
            ("amount", c.amount.map(Value::from)),
            ("reconcile", c.reconcile.map(Value::from)),
        ]);
        self.push("balance_check", id, c.action, &set);
        Ok(())
    }

    fn settlement(&mut self, c: SettlementChange) -> Result<(), Failed> {
        let month: ledger::Month = c
            .month
            .parse()
            .map_err(|_| Failed::new("month: `YYYY-MM`"))?;
        let party = |p: &str| self.names.id(Of::Party, p);
        let stipends = c
            .stipends
            .map(|all| {
                all.into_iter()
                    .map(|s| Ok(json!({ "party_id": party(&s.party)?, "amount": s.amount })))
                    .collect::<Result<Value, Failed>>()
            })
            .transpose()?;
        let action = if c.discard { Do::Discard } else { Do::Update };
        let set = given(vec![("stipends", stipends)]);
        let id = crate::staging::changes::id_of(month);
        self.push("settlement", id, action, &set);
        Ok(())
    }
}

/// The ID of what's changed, or a new one's.
fn one_of(action: Do, id: Option<Uuid>) -> Result<Uuid, Failed> {
    match (action, id) {
        (Do::Create, None) => Ok(Uuid::now_v7()),
        (Do::Create, Some(_)) => Err(Failed::new("id: a new one gets its own")),
        (_, id) => needed("id", id),
    }
}

/// A row's edit as the API takes it.
fn row_update(names: &Names, r: EditRow) -> Result<Value, Failed> {
    let mut out = Map::new();
    let mut set = |k: &str, v: Value| out.insert(k.to_owned(), v);
    if let Some(d) = r.decision {
        set("decision", json!(d));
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
        r.recurring.as_deref(),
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
                p.recurring.as_deref(),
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
            Resettable::Decision => ("decision", Value::Null),
            Resettable::Tags => ("tags", json!([])),
            Resettable::Splits => ("splits", Value::Null),
            Resettable::Counterparty
            | Resettable::Category
            | Resettable::Purpose
            | Resettable::Recurring => {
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
    recurring: Option<&str>,
) -> Result<Vec<(&'static str, Value)>, Failed> {
    let mut out = Vec::new();
    for (key, of, given) in [
        ("counterparty_id", Of::Counterparty, counterparty),
        ("recurring_id", Of::Recurring, recurring),
    ] {
        let id = match given.map(str::trim) {
            None => continue,
            Some("none") => None,
            Some(g) => Some(names.id(of, g)?),
        };
        out.push((key, json!(id)));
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
