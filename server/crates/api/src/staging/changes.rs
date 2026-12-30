//! What a set changes besides its file's rows. Each is one thing (a
//! transaction, a category…) and what it will be, as the body of the API
//! request that makes it. They're tried for real, then rolled back, to say
//! what each will be or why it can't be ([`check`]); committing carries them
//! out the same way ([`carry_out`]).

use std::collections::{HashMap, HashSet};

use ledger::{Amount, Month};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{Connection, PgConnection};
use store::staged_changes::ChangeRow;
use time::Date;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{ReviewState, Suggester, known};
use crate::auth::Principal;
use crate::balance_checks::{self, BalanceCheck, NewBalanceCheck};
use crate::common::Snapshot;
use crate::jobs::{self, JobPhase};
use crate::problem::Problem;
use crate::suggestions::Suggestions;
use crate::{
    accounts, categories, commodities, counterparties, parties, prices, recurring, settlements,
    tags, transactions,
};

/// Changes one set may hold, besides its file's rows.
pub(super) const MAX_CHANGES: usize = 500;

/// What a set can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Entity {
    Party,
    Commodity,
    Price,
    Account,
    Category,
    Counterparty,
    Tag,
    /// A recurring expense or income.
    Recurring,
    Transaction,
    BalanceCheck,
    /// A month's stipends. Its ID is the month:
    /// `00000000-0000-0000-0000-000000202606` for June 2026.
    Settlement,
}

impl Entity {
    const ALL: [Self; 11] = [
        Self::Party,
        Self::Commodity,
        Self::Price,
        Self::Account,
        Self::Category,
        Self::Counterparty,
        Self::Tag,
        Self::Recurring,
        Self::Transaction,
        Self::BalanceCheck,
        Self::Settlement,
    ];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Party => "party",
            Self::Commodity => "commodity",
            Self::Price => "price",
            Self::Account => "account",
            Self::Category => "category",
            Self::Counterparty => "counterparty",
            Self::Tag => "tag",
            Self::Recurring => "recurring",
            Self::Transaction => "transaction",
            Self::BalanceCheck => "balance_check",
            Self::Settlement => "settlement",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, Problem> {
        Self::ALL
            .into_iter()
            .find(|e| e.as_str() == s)
            .ok_or_else(Problem::internal)
    }

    /// What an edit sends, when that's the whole thing and not only the
    /// fields to change.
    const fn whole(self) -> &'static [&'static str] {
        match self {
            Self::Transaction => &[
                "date",
                "description",
                "notes",
                "tags",
                "external_refs",
                "splits",
            ],
            Self::Settlement => &["stipends"],
            _ => &[],
        }
    }

    /// The fields an edit can change, to put back what they were.
    const fn editable(self) -> &'static [&'static str] {
        match self {
            Self::Party | Self::Category | Self::Counterparty | Self::Tag => &["name"],
            Self::Commodity => &["code", "kind", "precision"],
            Self::Price => &["rate"],
            Self::Account => &[
                "name",
                "kind",
                "liquid",
                "archived",
                "credit_limit",
                "opening_balances",
            ],
            Self::Recurring => &[
                "name",
                "amounts",
                "rule",
                "first_due",
                "ends",
                "counterparty_id",
                "category_id",
                "purpose_id",
            ],
            Self::Transaction | Self::Settlement => self.whole(),
            Self::BalanceCheck => &[],
        }
    }
}

/// What a change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Create,
    Update,
    Delete,
}

impl Action {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, Problem> {
        match s {
            "create" => Ok(Self::Create),
            "update" => Ok(Self::Update),
            "delete" => Ok(Self::Delete),
            _ => Err(Problem::internal()),
        }
    }
}

/// One thing the set changes, besides its file's rows.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StagedChange {
    entity: Entity,
    /// What it changes; for a create, what the new one's ID will be.
    id: Uuid,
    action: Action,
    /// The body of the API request that makes it; absent for a delete.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    set: Option<Value>,
    /// As it was in the books when this was staged; absent for a create.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    before: Option<Value>,
    /// As it will be; absent for a delete.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    after: Option<Value>,
    /// Left out: committing doesn't make it.
    omitted: bool,
    /// Why it can't be committed.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    confirmed: bool,
    /// Its colour. Incomplete: it can't be committed (`problem`).
    /// Unconfirmed: an AI agent set it.
    pub(super) state: ReviewState,
    /// The AI agent that set it, unless a person has since.
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<Suggester>,
}

/// What to do to a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditAction {
    /// Add a new one, as `id`.
    Create,
    /// Change one that's in the books, or that the set creates.
    Update,
    /// Delete one that's in the books. One the set creates is no longer
    /// created.
    Delete,
    /// Take the change out of the set.
    Discard,
}

/// A change to stage, or to edit in the set.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeEdit {
    entity: Entity,
    /// For a create, a new UUID: the set's other changes and rows can refer
    /// to it.
    id: Uuid,
    /// Absent, only `omitted` or `confirmed` changes.
    action: Option<EditAction>,
    /// With `create` and `update`: fields of the API's own request to create
    /// or edit one. Those left out stay as staged, or as in the books. A
    /// balance check also takes `reconcile`: `true` reconciles it, `false`
    /// undoes its reconciliation.
    #[serde(default)]
    #[schema(value_type = Object)]
    set: Map<String, Value>,
    /// `true` leaves it out of the commit.
    omitted: Option<bool>,
    /// `true` confirms it, `false` unticks it.
    confirmed: Option<bool>,
}

impl ChangeEdit {
    pub(super) const fn key(&self) -> (Entity, Uuid) {
        (self.entity, self.id)
    }

    /// What it's about, for the audit log.
    pub(super) fn about(&self) -> Value {
        json!({ "entity": self.entity, "id": self.id })
    }
}

/// A change, by what it changes.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeRef {
    pub(super) entity: Entity,
    pub(super) id: Uuid,
}

fn state(c: &ChangeRow) -> ReviewState {
    if c.omitted {
        ReviewState::Omitted
    } else if c.problem.is_some() {
        ReviewState::Incomplete
    } else if c.agent_id.is_some() && !c.confirmed {
        ReviewState::Unconfirmed
    } else {
        ReviewState::Ready
    }
}

/// A set's changes.
pub(super) async fn list(db: &mut PgConnection, set: Uuid) -> Result<Vec<ChangeRow>, Problem> {
    let rows = store::staged_changes::list(&mut *db, &[set]).await?;
    Ok(rows.into_iter().map(|(_, c)| c).collect())
}

/// How many of each set's changes are in each state.
pub(super) async fn states(
    db: &mut PgConnection,
    sets: &[Uuid],
) -> Result<Vec<(Uuid, ReviewState)>, Problem> {
    let rows = store::staged_changes::list(&mut *db, sets).await?;
    Ok(rows.into_iter().map(|(id, c)| (id, state(&c))).collect())
}

/// Changes as the API shows them.
pub(super) async fn shown(
    db: &mut PgConnection,
    rows: Vec<ChangeRow>,
) -> Result<Vec<StagedChange>, Problem> {
    let by = super::suggesters(db, rows.iter().filter_map(|c| c.agent_id)).await?;
    rows.into_iter()
        .map(|c| {
            Ok(StagedChange {
                entity: Entity::parse(&c.entity)?,
                id: c.entity_id,
                action: Action::parse(&c.action)?,
                state: state(&c),
                agent: c.agent_id.map(|a| known(&by, a)).transpose()?,
                set: c.body,
                before: c.before,
                after: c.after,
                omitted: c.omitted,
                problem: c.problem,
                confirmed: c.confirmed,
            })
        })
        .collect()
}

// ------------------------------------------------- What a set creates ----

/// What the set's rows can refer to besides the books: what it creates.
#[derive(Default)]
pub(super) struct Created {
    here: HashSet<(Entity, Uuid)>,
    /// Omitted: nothing can refer to them now.
    pub(super) omitted: HashSet<Uuid>,
    /// The accounts, as suggesters see them.
    accounts: Vec<suggest::Account>,
}

impl Created {
    pub(super) async fn load(db: &mut PgConnection, set: Uuid) -> Result<Self, Problem> {
        #[derive(Deserialize)]
        struct Account {
            kind: String,
            owner_id: Uuid,
            liquid: bool,
            archived: bool,
        }
        let mut out = Self::default();
        for c in list(db, set).await? {
            if c.action != Action::Create.as_str() {
                continue;
            }
            if c.omitted {
                out.omitted.insert(c.entity_id);
                continue;
            }
            let entity = Entity::parse(&c.entity)?;
            out.here.insert((entity, c.entity_id));
            if entity == Entity::Account
                && let Some(a) = c.after
            {
                let a: Account = serde_json::from_value(a).map_err(|_| Problem::internal())?;
                out.accounts.push(suggest::Account {
                    id: c.entity_id,
                    kind: a.kind,
                    owner: a.owner_id,
                    liquid: a.liquid,
                    archived: a.archived,
                });
            }
        }
        Ok(out)
    }

    /// Your accounts, and those the set creates.
    pub(super) async fn accounts(
        &self,
        db: &mut PgConnection,
    ) -> Result<Vec<suggest::Account>, Problem> {
        let mut all = crate::suggestions::accounts(db).await?;
        for a in &self.accounts {
            if !all.iter().any(|b| b.id == a.id) {
                all.push(a.clone());
            }
        }
        Ok(all)
    }

    /// Whether the set creates it.
    pub(super) fn creates(&self, entity: Entity, id: Uuid) -> bool {
        self.here.contains(&(entity, id))
    }

    /// Whether there is one, in the books or here.
    pub(super) async fn has(
        &self,
        db: &mut PgConnection,
        entity: Entity,
        id: Uuid,
    ) -> Result<bool, Problem> {
        Ok(self.creates(entity, id) || current(db, entity, id).await?.is_some())
    }

    /// Refuses a label that's neither in the books nor here.
    pub(super) async fn require(
        &self,
        db: &mut PgConnection,
        entity: Entity,
        id: Option<Uuid>,
        what: &str,
    ) -> Result<(), Problem> {
        match id {
            Some(id) if !self.has(db, entity, id).await? => Err(Problem::invalid(format!(
                "{what}: no such {}",
                entity.as_str()
            ))),
            _ => Ok(()),
        }
    }
}

// ----------------------------------------------------------- Staging ----

/// The ID a month's settlement is staged as.
pub(crate) fn id_of(month: Month) -> Uuid {
    let digits: String = month.to_string().split('-').collect();
    Uuid::try_parse(&format!("{digits:0>32}")).unwrap_or_default()
}

fn month_of(id: Uuid) -> Result<Month, Problem> {
    let digits = id.simple().to_string();
    let (zeros, month) = digits.split_at(26);
    let (year, month) = month.split_at(4);
    format!("{year}-{month}")
        .parse()
        .ok()
        .filter(|_| zeros.bytes().all(|b| b == b'0'))
        .ok_or_else(|| Problem::invalid("a settlement's id is its month"))
}

/// What's in the books now.
async fn current(
    db: &mut PgConnection,
    entity: Entity,
    id: Uuid,
) -> Result<Option<Snapshot>, Problem> {
    match entity {
        Entity::Party => parties::snapshot(db, id).await,
        Entity::Commodity => commodities::snapshot(db, id).await,
        Entity::Price => prices::snapshot(db, id).await,
        Entity::Account => accounts::snapshot(db, id).await,
        Entity::Category => categories::snapshot(db, id).await,
        Entity::Counterparty => counterparties::snapshot(db, id).await,
        Entity::Tag => tags::snapshot(db, id).await,
        Entity::Recurring => recurring::snapshot(db, id).await,
        Entity::Transaction => transactions::snapshot(db, id).await,
        Entity::BalanceCheck => balance_checks::snapshot(db, id).await,
        Entity::Settlement => settlements::snapshot(db, month_of(id)?).await.map(Some),
    }
}

/// These fields of something the API shows, as a request sends them.
fn request(shown: &Value, fields: &[&str]) -> Map<String, Value> {
    let mut out: Map<String, Value> = fields
        .iter()
        .map(|f| ((*f).to_owned(), shown[*f].clone()))
        .collect();
    if let Some(Value::Array(splits)) = out.get_mut("splits") {
        for s in splits.iter_mut().filter_map(Value::as_object_mut) {
            s.remove("kind");
        }
    }
    // Absent from the answer means empty: `null` in a request.
    out.retain(|k, v| {
        !v.is_null()
            || matches!(
                k.as_str(),
                "notes"
                    | "credit_limit"
                    | "ends"
                    | "counterparty_id"
                    | "category_id"
                    | "purpose_id"
            )
    });
    out
}

/// A change's body edited: `set` over what it had.
fn merged(body: Option<Value>, set: Map<String, Value>) -> Map<String, Value> {
    let mut out = match body {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    };
    // Another reconciliation is of the difference there is now.
    if set.contains_key("reconcile") || set.contains_key("amount") {
        out.remove("difference");
    }
    out.extend(set);
    out
}

/// The body of an edit of something in the books: `set` over what `staged`
/// already changes of it, over what it is `now`.
fn edited(
    entity: Entity,
    now: &Value,
    staged: Option<&ChangeRow>,
    set: Map<String, Value>,
) -> Map<String, Value> {
    let mut body = request(now, entity.whole());
    if let Some(s) = staged.filter(|s| s.action == Action::Update.as_str()) {
        let was = s
            .before
            .as_ref()
            .map(|b| request(b, entity.whole()))
            .unwrap_or_default();
        if let Some(Value::Object(o)) = &s.body {
            let changed = o.iter().filter(|(k, v)| was.get(*k) != Some(*v));
            body.extend(changed.map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    merged(Some(Value::Object(body)), set)
}

/// Stages one edit in a locked set. `agent`: the one making it.
pub(super) async fn edit(
    db: &mut PgConnection,
    set: Uuid,
    e: ChangeEdit,
    agent: Option<Uuid>,
) -> Result<(), Problem> {
    if agent.is_some() && (e.confirmed.is_some() || e.omitted.is_some()) {
        return Err(Problem::invalid(
            "confirmed, omitted: only a person sets them",
        ));
    }
    let all = list(db, set).await?;
    let staged = all
        .iter()
        .find(|c| c.entity == e.entity.as_str() && c.entity_id == e.id);
    let created = staged.is_some_and(|c| c.action == Action::Create.as_str());
    let position = match staged {
        Some(c) => c.position,
        None if all.len() >= MAX_CHANGES => {
            return Err(Problem::invalid(format!(
                "a set holds at most {MAX_CHANGES} changes besides its file's rows"
            )));
        }
        None => all.iter().map(|c| c.position + 1).max().unwrap_or(0),
    };
    let row = |action: Action, body: Option<Map<String, Value>>, now: Option<Snapshot>| {
        let (before, base) = now.map_or((None, None), |n| (Some(n.shown), Some(n.version)));
        ChangeRow {
            entity: e.entity.as_str().to_owned(),
            entity_id: e.id,
            position,
            action: action.as_str().to_owned(),
            body: body.map(Value::Object),
            base,
            before,
            after: None,
            omitted: false,
            problem: None,
            agent_id: agent,
            confirmed: false,
        }
    };
    let gone = || Problem::invalid(format!("no such {}", e.entity.as_str()));
    let new = match e.action {
        None => None,
        Some(EditAction::Create) => {
            if staged.is_some() || current(db, e.entity, e.id).await?.is_some() {
                return Err(Problem::conflict("there's already one with this id"));
            }
            Some(row(Action::Create, Some(e.set), None))
        }
        Some(EditAction::Update) if created => {
            let body = staged.and_then(|c| c.body.clone());
            Some(row(Action::Create, Some(merged(body, e.set)), None))
        }
        Some(EditAction::Update) => {
            let now = current(db, e.entity, e.id).await?.ok_or_else(gone)?;
            let body = edited(e.entity, &now.shown, staged, e.set);
            if agent.is_some() && e.entity == Entity::Transaction {
                let was = edited(e.entity, &now.shown, staged, Map::new());
                bank_data(db, e.id, &was, &body).await?;
            }
            Some(row(Action::Update, Some(body), Some(now)))
        }
        Some(EditAction::Delete) if !created => {
            if e.entity == Entity::Settlement {
                return Err(Problem::invalid("a month's settlement isn't deleted"));
            }
            let now = current(db, e.entity, e.id).await?.ok_or_else(gone)?;
            Some(row(Action::Delete, None, Some(now)))
        }
        Some(EditAction::Delete | EditAction::Discard) => {
            if staged.is_none() {
                return Err(Problem::invalid("the set has no such change"));
            }
            store::staged_changes::remove(&mut *db, set, e.entity.as_str(), e.id).await?;
            if created {
                store::staged_changes::forget(&mut *db, set, e.id).await?;
            }
            return Ok(());
        }
    };
    let mut new = match (new, staged) {
        (Some(n), _) => n,
        (None, Some(s)) => s.clone(),
        (None, None) => return Err(Problem::invalid("the set has no such change")),
    };
    if let Some(o) = e.omitted {
        new.omitted = o;
    }
    if let Some(c) = e.confirmed {
        new.confirmed = c;
    }
    store::staged_changes::put(&mut *db, set, &new).await?;
    Ok(())
}

/// Refuses an agent's edit of what a transaction's bank file said: its date,
/// its description, and what it moved in the accounts the file was for.
async fn bank_data(
    db: &mut PgConnection,
    id: Uuid,
    was: &Map<String, Value>,
    now: &Map<String, Value>,
) -> Result<(), Problem> {
    if !store::imports::from_file(&mut *db, id).await? {
        return Ok(());
    }
    let accounts: HashSet<Uuid> = store::imports::rows_of_transaction(&mut *db, id)
        .await?
        .into_iter()
        .map(|r| r.account_id)
        .collect();
    let moved = |body: &Map<String, Value>| -> Result<HashMap<(Uuid, Uuid), Amount>, Problem> {
        let mut out: HashMap<(Uuid, Uuid), Amount> = HashMap::new();
        let splits = body.get("splits").cloned().unwrap_or_default();
        let splits: Vec<transactions::NewSplit> = read(splits)?;
        for (account, commodity, quantity) in splits.iter().flat_map(|s| s.moves()) {
            if accounts.contains(&account) {
                let sum = out.entry((account, commodity)).or_default();
                *sum = sum
                    .checked_add(quantity)
                    .map_err(|_| Problem::invalid("splits: the amounts are too big"))?;
            }
        }
        out.retain(|_, a| !a.as_decimal().is_zero());
        Ok(out)
    };
    let same = |f: &str| was.get(f) == now.get(f);
    if same("date") && same("description") && moved(was)? == moved(now)? {
        Ok(())
    } else {
        Err(Problem::invalid(
            "it came from a bank file: its date, its description and the amount in the file's \
             account can't be changed",
        ))
    }
}

/// Tries the whole set, in the order a commit makes it and without its
/// file's rows, and rolls it back: what each change will be, or why it can't
/// be. `touched`: what a request just edited, which has to work. True if
/// something other than those came out different.
pub(super) async fn check(
    db: &mut PgConnection,
    principal: Principal,
    set: Uuid,
    today: Date,
    touched: &HashSet<(Entity, Uuid)>,
) -> Result<bool, Problem> {
    let rows = list(db, set).await?;
    if rows.is_empty() {
        return Ok(false);
    }
    let filed: HashSet<Uuid> = store::imports::statements(&mut *db, &[set])
        .await?
        .into_iter()
        .filter_map(|(_, s)| s.effective_account())
        .collect();
    let mut trial = db.begin().await?;
    let mut tried = Vec::new();
    for c in ordered(rows)? {
        let mut one = c.clone();
        let mut step = trial.begin().await?;
        match apply(&mut step, principal, &c, today, &filed).await {
            Ok(mut after) => {
                step.commit().await?;
                let shown = after.as_mut().and_then(Value::as_object_mut);
                if let Some(difference) = shown.and_then(|a| a.remove("seen"))
                    && let Some(Value::Object(body)) = &mut one.body
                {
                    body.insert("difference".to_owned(), difference);
                }
                one.after = after;
                one.problem = None;
            }
            Err(p) if p.status >= 500 => return Err(p),
            Err(p) => {
                step.rollback().await?;
                one.problem = Some(p.detail.clone().unwrap_or_else(|| p.title.clone()));
                if touched.contains(&(Entity::parse(&c.entity)?, c.entity_id)) {
                    return Err(about(&c)(p));
                }
            }
        }
        tried.push((c, one));
    }
    trial.rollback().await?;
    let mut changed = false;
    for (was, now) in tried {
        // Edited back to what's in the books: nothing to commit.
        if now.action == Action::Update.as_str() && now.problem.is_none() && now.before == now.after
        {
            store::staged_changes::remove(&mut *db, set, &now.entity, now.entity_id).await?;
        } else if was.problem != now.problem || was.after != now.after || was.body != now.body {
            changed |= !touched.contains(&(Entity::parse(&now.entity)?, now.entity_id));
            store::staged_changes::put(&mut *db, set, &now).await?;
        }
    }
    Ok(changed)
}

/// Why the set can't be committed, if a change can't be.
pub(super) fn blocker(rows: &[ChangeRow]) -> Option<Problem> {
    let c = rows.iter().find(|c| state(c) == ReviewState::Incomplete)?;
    let why = c.problem.clone().unwrap_or_default();
    Some(about(c)(Problem::conflict(why)))
}

/// Which part of a commit a change is made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// Before the file's rows, which can refer to it.
    Before,
    After,
}

/// A change's place in a commit: what others refer to is made first and
/// deleted last, and a name is freed before it's taken.
fn place(c: &ChangeRow) -> Result<(u8, u8), Problem> {
    let entity = Entity::parse(&c.entity)?;
    let kind = match entity {
        Entity::Party => 0,
        Entity::Commodity => 1,
        Entity::Category | Entity::Counterparty | Entity::Tag => 2,
        Entity::Account => 3,
        _ => 4,
    };
    Ok(match (entity, Action::parse(&c.action)?) {
        (Entity::Price, Action::Delete) => (3, 0),
        (Entity::Price, _) => (3, 1),
        (Entity::Transaction, Action::Delete) => (4, 0),
        (Entity::Transaction, Action::Update) => (5, 0),
        (Entity::Transaction, Action::Create) => (6, 0),
        (Entity::Account, Action::Update) => (7, 0),
        (Entity::BalanceCheck, Action::Delete) => (8, 0),
        (Entity::BalanceCheck, _) => (9, 0),
        (Entity::Settlement, _) => (10, 0),
        // It can name what the set creates.
        (Entity::Recurring, Action::Update) => (2, 0),
        (_, Action::Update) => (0, kind),
        (_, Action::Create) => (1, kind),
        (_, Action::Delete) => (11, 4 - kind),
    })
}

/// The changes a commit makes, in its order.
fn ordered(rows: Vec<ChangeRow>) -> Result<Vec<ChangeRow>, Problem> {
    let mut placed = rows
        .into_iter()
        .filter(|c| !c.omitted)
        .map(|c| Ok((place(&c)?, c)))
        .collect::<Result<Vec<_>, Problem>>()?;
    placed.sort_by_key(|(place, c)| (*place, c.position));
    Ok(placed.into_iter().map(|(_, c)| c).collect())
}

/// Makes the changes of one part of a commit, and returns the accounts it
/// created.
pub(super) async fn carry_out(
    db: &mut PgConnection,
    suggestions: &Suggestions,
    principal: Principal,
    set: Uuid,
    today: Date,
    part: Part,
) -> Result<HashSet<Uuid>, Problem> {
    let mut accounts = HashSet::new();
    let mut changes = Vec::new();
    for c in ordered(list(db, set).await?)? {
        if (place(&c)?.0 <= 3) == (part == Part::Before) {
            changes.push(c);
        }
    }
    if !changes.is_empty() {
        jobs::phase(JobPhase::Changes, changes.len()).await;
    }
    for c in changes {
        jobs::step(1).await;
        apply(db, principal, &c, today, &HashSet::new())
            .await
            .map_err(about(&c))?;
        if c.entity == Entity::Account.as_str() && c.action == Action::Create.as_str() {
            accounts.insert(c.entity_id);
        }
    }
    // Last: the set's own transactions, and its edits, are what they are.
    if part == Part::After {
        let mut matching = ordered(list(db, set).await?)?;
        matching.retain(|c| {
            c.entity == Entity::Recurring.as_str()
                && c.action == Action::Create.as_str()
                && c.body.as_ref().is_some_and(|b| b["match_past"] == true)
        });
        if !matching.is_empty() {
            jobs::phase(JobPhase::Payments, matching.len()).await;
            let model = suggestions.trained(db).await?;
            for c in matching {
                recurring::match_past(db, model.clone(), principal, c.entity_id, today).await?;
                jobs::step(1).await;
            }
        }
    }
    Ok(accounts)
}

/// What it changes, in front of an error's detail.
fn about(c: &ChangeRow) -> impl Fn(Problem) -> Problem {
    let shown = c.after.as_ref().or(c.before.as_ref()).or(c.body.as_ref());
    let name = ["name", "code", "description"]
        .iter()
        .find_map(|f| shown.and_then(|s| s[*f].as_str()))
        .map(|n| format!(" {n:?}"))
        .unwrap_or_default();
    let what = format!("{}{name}", c.entity.replace('_', " "));
    move |mut p| {
        p.detail = Some(format!(
            "{what}: {}",
            p.detail.as_deref().unwrap_or(&p.title)
        ));
        p
    }
}

fn read<T: DeserializeOwned>(body: Value) -> Result<T, Problem> {
    serde_json::from_value(body).map_err(|e| Problem::invalid(e.to_string()))
}

fn show<T: Serialize>(item: T) -> Result<Option<Value>, Problem> {
    serde_json::to_value(item)
        .map(Some)
        .map_err(|_| Problem::internal())
}

/// Makes one change, with every check the API makes, and returns what it
/// became. `filed`: the accounts of a file whose rows aren't in yet.
async fn apply(
    db: &mut PgConnection,
    principal: Principal,
    c: &ChangeRow,
    today: Date,
    filed: &HashSet<Uuid>,
) -> Result<Option<Value>, Problem> {
    let done = send(db, principal, c, today, filed).await;
    let mut after = done.map_err(|p| match p.status {
        404 => Problem::conflict("it was deleted since"),
        412 => Problem::conflict("it changed in the books since"),
        _ => p,
    })?;
    // Not known until it's made.
    if c.action == Action::Create.as_str()
        && let Some(o) = after.as_mut().and_then(Value::as_object_mut)
    {
        o.retain(|k, _| !matches!(k.as_str(), "import_batch_id" | "created_at"));
    }
    // A price's is the time it was set: now, whenever it's tried.
    if let Some(o) = after.as_mut().and_then(Value::as_object_mut)
        && o.remove("fetched_at").is_some()
        && let Some(at) = c.before.as_ref().and_then(|b| b.get("fetched_at"))
    {
        o.insert("fetched_at".to_owned(), at.clone());
    }
    Ok(after)
}

async fn send(
    db: &mut PgConnection,
    principal: Principal,
    c: &ChangeRow,
    today: Date,
    filed: &HashSet<Uuid>,
) -> Result<Option<Value>, Problem> {
    /// The same three functions in each module.
    macro_rules! simple {
        ($module:ident, $id:expr, $action:expr, $version:expr, $body:expr) => {
            match $action {
                Action::Create => show($module::create_in(db, principal, $id, read($body)?).await?),
                Action::Update => {
                    show($module::update_in(db, principal, $id, $version, read($body)?).await?)
                }
                Action::Delete => {
                    $module::delete_in(db, principal, $id, $version).await?;
                    Ok(None)
                }
            }
        };
    }
    let (id, action) = (c.entity_id, Action::parse(&c.action)?);
    let version = c.base.unwrap_or_default();
    let body = c.body.clone().unwrap_or_default();
    match Entity::parse(&c.entity)? {
        Entity::Party => simple!(parties, id, action, version, body),
        Entity::Commodity => simple!(commodities, id, action, version, body),
        Entity::Price => simple!(prices, id, action, version, body),
        Entity::Account => simple!(accounts, id, action, version, body),
        Entity::Category => simple!(categories, id, action, version, body),
        Entity::Counterparty => simple!(counterparties, id, action, version, body),
        Entity::Tag => simple!(tags, id, action, version, body),
        Entity::Recurring => match action {
            Action::Create => {
                show(recurring::create_in(db, principal, id, read(body)?, today).await?)
            }
            Action::Update => {
                show(recurring::update_in(db, principal, id, version, read(body)?).await?)
            }
            Action::Delete => {
                recurring::delete_in(db, principal, id, version).await?;
                Ok(None)
            }
        },
        Entity::Transaction => match action {
            Action::Create => show(transactions::create_as(db, principal, id, read(body)?).await?),
            Action::Update => {
                show(transactions::update_in(db, principal, id, version, read(body)?).await?)
            }
            Action::Delete => {
                transactions::delete_in(db, principal, id, version).await?;
                Ok(None)
            }
        },
        Entity::BalanceCheck => {
            if action == Action::Delete {
                balance_checks::delete_in(db, principal, id, version).await?;
                return Ok(None);
            }
            check_balance(db, principal, id, action, body, today, filed).await
        }
        Entity::Settlement => {
            show(settlements::update_in(db, principal, month_of(id)?, version, read(body)?).await?)
        }
    }
}

/// Records a balance check, or reconciles one, or undoes that.
async fn check_balance(
    db: &mut PgConnection,
    principal: Principal,
    id: Uuid,
    action: Action,
    body: Value,
    today: Date,
    filed: &HashSet<Uuid>,
) -> Result<Option<Value>, Problem> {
    let Value::Object(mut body) = body else {
        return Err(Problem::internal());
    };
    let reconcile: Option<bool> = read(body.remove("reconcile").unwrap_or_default())?;
    let seen: Option<Amount> = read(body.remove("difference").unwrap_or_default())?;
    let check: BalanceCheck = if action == Action::Create {
        let new: NewBalanceCheck = read(Value::Object(body))?;
        balance_checks::create_in(db, principal, id, new, today).await?
    } else {
        if let Some(field) = body.keys().next() {
            return Err(Problem::invalid(format!(
                "{field}: a balance check is reconciled or deleted, never edited"
            )));
        }
        balance_checks::current(db, id)
            .await?
            .ok_or_else(Problem::not_found)?
    };
    let mut reconciliation = None;
    let check = match (reconcile, check.open_difference()) {
        (Some(true), Some(difference)) => {
            if filed.contains(&check.account_id()) {
                return Err(Problem::conflict(
                    "the file's rows are in the same account: it can be reconciled once \
                     they're committed",
                ));
            }
            reconciliation = Some(difference);
            let seen = seen.unwrap_or(difference);
            balance_checks::reconcile_in(db, principal, id, seen).await?
        }
        (Some(true), None) if action == Action::Update => {
            return Err(Problem::conflict("only an open check can be reconciled"));
        }
        (Some(false), _) if action == Action::Update => {
            balance_checks::unreconcile_in(db, principal, id).await?
        }
        _ => check,
    };
    let kind = balance_checks::account_kind(db, check.account_id()).await?;
    let owed = balance_checks::owed_positive(&kind);
    let mut shown = serde_json::to_value(check).map_err(|_| Problem::internal())?;
    if let Some(o) = shown.as_object_mut() {
        o.remove("candidates");
        if let Some(d) = reconciliation {
            // Made anew on commit.
            o.remove("reconciled");
            // What it adds to the account, as its transaction will say.
            let adds = if owed { d } else { -d };
            o.insert("reconciliation".to_owned(), json!(adds));
            o.insert("seen".to_owned(), json!(d));
        }
    }
    Ok(Some(shown))
}

// ------------------------------------------------------------- Undoing ----

fn month_in(e: &store::undo::Entry) -> Result<Month, Problem> {
    e.after
        .as_ref()
        .and_then(|a| a["month"].as_str()?.parse().ok())
        .ok_or_else(Problem::internal)
}

async fn now(
    db: &mut PgConnection,
    entity: Entity,
    e: &store::undo::Entry,
) -> Result<Option<Snapshot>, Problem> {
    match entity {
        Entity::Settlement => settlements::snapshot(db, month_in(e)?).await.map(Some),
        _ => current(db, entity, e.entity_id).await,
    }
}

/// Refuses to undo what a committed set made or edited, if it changed since.
pub(crate) async fn unchanged(
    db: &mut PgConnection,
    e: &store::undo::Entry,
) -> Result<(), Problem> {
    let Ok(entity) = Entity::parse(&e.entity) else {
        return Ok(());
    };
    // An account's numbers go with it. A month had funders once.
    let strip = |mut v: Value| {
        if let Some(o) = v.as_object_mut() {
            o.remove("numbers");
            if entity == Entity::Settlement {
                o.remove("funders");
            }
        }
        v
    };
    let now = match entity {
        // Recorded before what it matched, which is undone with it. Undoing
        // it's refused if anything else pays it.
        Entity::Recurring if e.action == Action::Create.as_str() => {
            recurring::unpaid(db, e.entity_id).await?
        }
        _ => now(db, entity, e).await?,
    };
    let now = now.map(|n| strip(n.shown));
    // A balance check's own fields never change; the rest follows the books.
    let same = match entity {
        Entity::BalanceCheck => now.is_some(),
        _ => now.is_some() && now == e.after.clone().map(strip),
    };
    if same {
        return Ok(());
    }
    let name = e.after.as_ref().and_then(|a| {
        ["name", "code", "description"]
            .iter()
            .find_map(|f| a[*f].as_str())
    });
    let what = name.map_or_else(
        || format!("the {}", e.entity.replace('_', " ")),
        |n| format!("{n:?}"),
    );
    Err(Problem::conflict(format!(
        "{what} changed since: undo the later change first"
    )))
}

/// Undoes one entry of a committed set that made or edited something.
pub(crate) async fn undo(
    db: &mut PgConnection,
    principal: Principal,
    e: &store::undo::Entry,
    today: Date,
) -> Result<(), Problem> {
    let Ok(entity) = Entity::parse(&e.entity) else {
        return Ok(());
    };
    let action = match e.action.as_str() {
        "create" => Action::Delete,
        _ => Action::Update,
    };
    if entity == Entity::Settlement {
        return settlements::undo(db, principal, month_in(e)?, e.before.as_ref()).await;
    }
    if entity == Entity::Transaction && action == Action::Delete {
        // Adjustments included: a reconciliation it made.
        return transactions::delete_one(db, principal, e.entity_id).await;
    }
    if entity == Entity::Recurring && action == Action::Delete {
        return recurring::undo_create(db, principal, e.entity_id).await;
    }
    let now = now(db, entity, e).await?.ok_or_else(Problem::internal)?;
    let body = e
        .before
        .as_ref()
        .map(|b| Value::Object(request(b, entity.editable())));
    let row = ChangeRow {
        entity: e.entity.clone(),
        entity_id: e.entity_id,
        position: 0,
        action: action.as_str().to_owned(),
        body,
        base: Some(now.version),
        before: None,
        after: e.after.clone(),
        omitted: false,
        problem: None,
        agent_id: None,
        confirmed: false,
    };
    apply(db, principal, &row, today, &HashSet::new())
        .await
        .map_err(about(&row))?;
    Ok(())
}
