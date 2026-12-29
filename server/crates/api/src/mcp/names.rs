//! Names in place of IDs. Everything the ledger refers to has a unique one:
//! an account's comes with its owner's (`Alex · Checking`), a commodity's is
//! its code. What a tool is given is looked up; what the API answers is
//! rewritten, `category_id` becoming `category`.

use std::collections::HashMap;

use ledger::AccountNumber;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::api::{Api, Failed};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Of {
    Account,
    Party,
    Category,
    Counterparty,
    Tag,
    Commodity,
    Recurring,
}

const ALL: [(Of, &str); 7] = [
    (Of::Party, "/parties"),
    (Of::Account, "/accounts"),
    (Of::Category, "/categories"),
    (Of::Counterparty, "/counterparties"),
    (Of::Tag, "/tags"),
    (Of::Commodity, "/commodities"),
    (Of::Recurring, "/recurring"),
];

impl Of {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Party => "party",
            Self::Category => "category",
            Self::Counterparty => "counterparty",
            Self::Tag => "tag",
            Self::Commodity => "commodity",
            Self::Recurring => "recurring",
        }
    }

    /// What the API calls a change to.
    pub fn entity(word: &str) -> Option<Self> {
        ALL.iter().map(|(of, _)| *of).find(|of| of.word() == word)
    }

    /// What a field ending in `_id` refers to.
    fn field(key: &str) -> Option<Self> {
        Some(match key {
            "account_id" | "transfer_account_id" => Self::Account,
            "owner_id" | "purpose_id" | "party_id" | "funder_id" | "business_id" => Self::Party,
            "category_id" => Self::Category,
            "recurring_id" => Self::Recurring,
            "counterparty_id" => Self::Counterparty,
            "commodity_id" | "currency_id" | "value_in_id" | "base_id" | "quote_id" => {
                Self::Commodity
            }
            _ => return None,
        })
    }
}

/// Fields that say nothing to an agent: how the web app draws a row or
/// follows a price being fetched, and the machinery's own identifiers.
const DROPPED: [&str; 13] = [
    "chosen",
    "decided",
    "entity_id",
    "fetching",
    "file_sha256",
    "filter",
    "fingerprint",
    "not_applicable",
    "options",
    "savings_filter",
    "suggester",
    "undo_days",
    "version",
];

struct Named {
    id: Uuid,
    /// What it's shown as.
    label: String,
    /// What it's called: an account's label also has its owner.
    name: String,
}

pub struct Names {
    /// As the API lists them.
    pub items: HashMap<Of, Vec<Value>>,
    named: HashMap<Of, Vec<Named>>,
    labels: HashMap<Uuid, String>,
}

impl Names {
    pub fn empty() -> Self {
        Self {
            items: HashMap::new(),
            named: HashMap::new(),
            labels: HashMap::new(),
        }
    }

    pub async fn load(api: &Api) -> Result<Self, Failed> {
        let mut names = Self::empty();
        for (of, path) in ALL {
            names.add(of, api.all(path).await?);
        }
        Ok(names)
    }

    fn add(&mut self, of: Of, items: Vec<Value>) {
        let named = self.name(of, &items);
        self.named.insert(of, named);
        self.items.insert(of, items);
    }

    /// Also knows one that's only staged, or by another name there.
    pub fn stage(&mut self, of: Of, item: Value) {
        let label = id(&item["id"]).and_then(|i| self.label(i));
        let mut named = self.name(of, std::slice::from_ref(&item));
        // One that's in the books is shown as it's called there.
        if let (Some(id), Some(label)) = (id(&item["id"]), label) {
            self.labels.insert(id, label);
        }
        let known = self.named.entry(of).or_default();
        known.retain(|k| !named.iter().any(|n| n.id == k.id && n.label == k.label));
        known.append(&mut named);
    }

    fn name(&mut self, of: Of, items: &[Value]) -> Vec<Named> {
        let mut named = Vec::new();
        for i in items {
            let key = if of == Of::Commodity { "code" } else { "name" };
            let (Some(id), Some(name)) = (id(&i["id"]), i[key].as_str()) else {
                continue;
            };
            let owner = self::id(&i["owner_id"]).and_then(|o| self.labels.get(&o));
            let label = match owner {
                Some(o) => format!("{o} · {name}"),
                None => name.to_owned(),
            };
            self.labels.insert(id, label.clone());
            named.push(Named {
                id,
                label,
                name: name.to_owned(),
            });
        }
        named
    }

    /// The ID behind a name (any case), or an ID as is.
    pub fn id(&self, of: Of, given: &str) -> Result<Uuid, Failed> {
        let given = given.trim();
        let all = self.named.get(&of).map_or(&[][..], Vec::as_slice);
        if let Ok(id) = Uuid::try_parse(given)
            && all.iter().any(|n| n.id == id)
        {
            return Ok(id);
        }
        let wanted = given.to_lowercase();
        let called = |f: fn(&Named) -> &str| -> Vec<&Named> {
            let same = |n: &&Named| f(n).to_lowercase() == wanted;
            all.iter().filter(same).collect()
        };
        let mut found = called(|n| &n.label);
        if found.is_empty() {
            found = called(|n| &n.name);
        }
        match found[..] {
            [one] => Ok(one.id),
            [] => Err(Failed::new(unknown(of, given, all))),
            _ => Err(Failed::new(format!(
                "{given:?} is more than one {}: {}",
                of.word(),
                list(found.iter().map(|n| &*n.label)),
            ))),
        }
    }

    /// What an ID is shown as.
    pub fn label(&self, id: Uuid) -> Option<String> {
        self.labels.get(&id).cloned()
    }

    pub fn ids(&self, of: Of, given: &[String]) -> Result<Vec<Uuid>, Failed> {
        given.iter().map(|g| self.id(of, g)).collect()
    }

    /// As `ids`, where `none` asks for what has no value there.
    pub fn ids_or_none(&self, of: Of, given: &[String]) -> Result<Vec<Option<Uuid>>, Failed> {
        given
            .iter()
            .map(|g| match g.trim() {
                "none" => Ok(None),
                g => self.id(of, g).map(Some),
            })
            .collect()
    }

    /// Tags as they're spelled, new ones as given.
    pub fn tags(&self, given: &[String]) -> Vec<String> {
        given
            .iter()
            .map(|g| {
                let known = self.id(Of::Tag, g).ok().and_then(|id| self.label(id));
                known.unwrap_or_else(|| g.trim().to_owned())
            })
            .collect()
    }

    /// The API's answer with names for IDs. One whose name is gone (it was
    /// deleted since) keeps its ID.
    pub fn rewrite(&self, v: Value) -> Value {
        match v {
            Value::Array(items) => items.into_iter().map(|i| self.rewrite(i)).collect(),
            Value::Object(o) => Value::Object(self.rewrite_object(o)),
            v => v,
        }
    }

    fn rewrite_object(&self, mut o: Map<String, Value>) -> Map<String, Value> {
        // A suggestion's value is an ID of whatever its label says.
        if o.contains_key("label")
            && let Some(v) = o.get_mut("value")
            && let Some(name) = id(v).and_then(|i| self.labels.get(&i))
        {
            *v = name.as_str().into();
        }
        o.into_iter()
            .filter(|(k, _)| !DROPPED.contains(&k.as_str()))
            .map(|(k, v)| {
                if k == "raw" {
                    return (k, mask(v));
                }
                if let (Some(_), Some(short)) = (Of::field(&k), k.strip_suffix("_id")) {
                    if v.is_null() {
                        return (short.to_owned(), v);
                    }
                    if let Some(name) = id(&v).and_then(|i| self.labels.get(&i)) {
                        return (short.to_owned(), name.as_str().into());
                    }
                }
                (k, self.rewrite(v))
            })
            .collect()
    }
}

fn id(v: &Value) -> Option<Uuid> {
    v.as_str().and_then(|s| Uuid::try_parse(s).ok())
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let quoted: Vec<String> = names.map(|n| format!("{n:?}")).collect();
    quoted.join(", ")
}

/// How many names an error offers.
const OFFERED: usize = 40;

fn unknown(of: Of, given: &str, all: &[Named]) -> String {
    let wanted = given.to_lowercase();
    let near: Vec<&str> = all
        .iter()
        .filter(|n| {
            let label = n.label.to_lowercase();
            label.contains(&wanted) || wanted.contains(&n.name.to_lowercase())
        })
        .map(|n| &*n.label)
        .take(OFFERED)
        .collect();
    let word = of.word();
    if !near.is_empty() {
        format!(
            "no {word} named {given:?}; similar: {}",
            list(near.into_iter())
        )
    } else if all.len() <= OFFERED {
        format!(
            "no {word} named {given:?}; there are: {}",
            list(all.iter().map(|n| &*n.label))
        )
    } else {
        format!("no {word} named {given:?}")
    }
}

/// A bank row as its file had it, less any account or card number, which
/// some banks' files repeat on every row: only its last four stay.
fn mask(raw: Value) -> Value {
    let Value::Object(fields) = raw else {
        return raw;
    };
    let numbered = |key: &str| {
        let key = key.to_lowercase();
        ["acc", "card", "iban"].iter().any(|w| key.contains(w))
    };
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).count();
    fields
        .into_iter()
        .map(|(k, v)| match v.as_str() {
            Some(s) if numbered(&k) && digits(s) > 4 => {
                let masked = AccountNumber::new(s).map_or(String::new(), |n| n.to_string());
                (k, masked.into())
            }
            _ => (k, v),
        })
        .collect::<Map<_, _>>()
        .into()
}

#[cfg(test)]
mod tests;
