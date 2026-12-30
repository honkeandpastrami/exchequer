//! `ranked`, version 1: a retriever proposes values for each label, and a
//! ranker trained on this ledger says how likely each is to be right.
//!
//! - **The retriever** finds past transactions four ways: the most alike by
//!   bank text ([`crate::lexical`]'s index), those with exactly the same
//!   text, those of the same amount on the same account, and those of
//!   counterparties whose name is in the text. The distinct values they had,
//!   plus the accounts of the row's potential transfer matches, what it may
//!   pay that's recurring, and the usual categories and purposes, are the
//!   candidates.
//! - **The ranker** is gradient-boosted trees, one model a label. A sample is
//!   a past transaction and one candidate, right or wrong, with what was
//!   known before that transaction's day: every past transaction gives right
//!   and wrong samples alike.
//! - **Calibration:** a ranker trained on the older samples scores the newer
//!   ones, and each score is fitted to how often it was right ([`Curve`]).
//!
//! Trees take seconds to train and hold as the ledger grows, so they're
//! learned apart ([`Method::learn`]) from the index, which is always current.
//! Until there are any, or for a label with too little history, `lexical-knn`'s
//! vote answers.

use std::collections::{BTreeMap, HashMap, HashSet};

use forust_ml::objective::ObjectiveType;
use forust_ml::{GradientBooster, Matrix};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use suggest::{
    Due, Facts, Guess, History, Identity, Label, Method, Proposal, Row, Statement, Suggester,
    Value, labeled,
};
use time::{Date, Duration};
use uuid::Uuid;

use crate::calibrate::Curve;
use crate::lexical::{Ex, Model as Index, Query};
use crate::normalize;
use crate::params::{K, MIN_SIMILARITY, PRIOR, ranked::*};

pub struct Ranked;

impl Method for Ranked {
    fn name(&self) -> &'static str {
        "ranked"
    }

    fn version(&self) -> &'static str {
        "1"
    }

    fn learn(&self, history: &History) -> Option<serde_json::Value> {
        let model = Model::new(self, history, None);
        let learned = model.learn(&history.recurring);
        (!learned.labels.is_empty())
            .then(|| serde_json::to_value(learned).ok())
            .flatten()
    }

    fn train(&self, history: &History, learned: Option<&serde_json::Value>) -> Box<dyn Suggester> {
        Box::new(Model::new(self, history, learned))
    }
}

/// What the ranker learned, as stored.
#[derive(Default, Serialize, Deserialize)]
struct Learned {
    /// The history it's from.
    snapshot: String,
    /// By label: its trees, and what their scores mean.
    labels: BTreeMap<String, Stored>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    trees: String,
    curve: Vec<(f32, u16)>,
}

struct Ranker {
    trees: GradientBooster,
    curve: Curve,
}

pub struct Model {
    /// The index, and what answers without a ranker.
    index: Index,
    rankers: BTreeMap<Label, Ranker>,
    identity: Identity,
    /// Each counterparty's name, as texts are compared.
    names: Vec<(Uuid, String)>,
    /// Account → its examples, oldest first.
    by_account: HashMap<Uuid, Vec<u32>>,
}

/// A value proposed for a label, and what's known of it.
struct Candidate {
    value: Value,
    /// What it's like, for its reason: the closest past transaction with it.
    like: Option<u32>,
    known: [f64; FEATURES],
}

/// What the retriever found for a row.
struct Found {
    /// By text: `(example, weight, similarity)`, heaviest first.
    near: Vec<(u32, f32, f32)>,
    /// With exactly this text, latest first.
    same: Vec<u32>,
    /// With this amount on this account, latest first.
    amount: Vec<u32>,
    /// Counterparties named in the text.
    named: Vec<Uuid>,
    /// On this account, in the past year.
    recent: Vec<u32>,
}

/// A share of `of`, unknown of nothing.
fn share(n: f64, of: f64) -> f64 {
    if of > 0.0 { n / of } else { f64::NAN }
}

/// How far apart two amounts are, as the logarithm of their ratio.
fn apart(a: Decimal, b: Decimal) -> f64 {
    let ln = |d: Decimal| (d.abs().to_f64().unwrap_or(0.0) + 0.01).ln();
    (ln(a) - ln(b)).abs()
}

fn days(from: Date, to: Date) -> f64 {
    ((to - from).whole_days().max(0) as f64 + 1.0).ln()
}

fn smallest(it: impl Iterator<Item = f64>) -> f64 {
    it.fold(f64::NAN, f64::min)
}

fn booster() -> GradientBooster {
    GradientBooster::default()
        .set_objective_type(ObjectiveType::LogLoss)
        .set_iterations(TREES)
        .set_max_depth(DEPTH)
        .set_learning_rate(LEARNING_RATE)
        .set_min_leaf_weight(LEAF_WEIGHT)
        .set_parallel(false)
}

/// Samples: one row's candidates after another's.
#[derive(Default)]
struct Samples {
    known: Vec<[f64; FEATURES]>,
    right: Vec<bool>,
    /// Where each row's candidates end.
    ends: Vec<usize>,
}

impl Samples {
    /// Trees trained on the first `rows` rows.
    fn fit(&self, rows: usize) -> Option<GradientBooster> {
        let n = self.ends[..rows].last().copied()?;
        // Nothing to tell apart.
        if self.right[..n].iter().all(|r| *r == self.right[0]) {
            return None;
        }
        let right: Vec<f64> = self.right[..n]
            .iter()
            .map(|r| if *r { 1.0 } else { 0.0 })
            .collect();
        let data = columns(&self.known[..n]);
        let mut trees = booster();
        trees
            .fit(
                &Matrix::new(&data, n, FEATURES),
                &right,
                &vec![1.0; n],
                None,
            )
            .ok()?;
        Some(trees)
    }

    /// The scores of the rows from `from` on: the first choice's, and whether
    /// it was right.
    fn tops(&self, trees: &GradientBooster, from: usize) -> Vec<(f32, bool)> {
        let mut start = from.checked_sub(1).map_or(0, |i| self.ends[i]);
        let first = start;
        let scores = score(trees, &self.known[start..]);
        let mut out = Vec::new();
        for end in &self.ends[from..] {
            if let Some(best) = best(&scores[start - first..end - first]) {
                out.push((
                    scores[start - first + best] as f32,
                    self.right[start + best],
                ));
            }
            start = *end;
        }
        out
    }
}

/// Column by column, as the trees take it.
fn columns(rows: &[[f64; FEATURES]]) -> Vec<f64> {
    (0..FEATURES)
        .flat_map(|f| rows.iter().map(move |r| r[f]))
        .collect()
}

/// Each candidate's score, 0 to 1.
fn score(trees: &GradientBooster, known: &[[f64; FEATURES]]) -> Vec<f64> {
    if known.is_empty() {
        return Vec::new();
    }
    let data = columns(known);
    trees
        .predict(&Matrix::new(&data, known.len(), FEATURES), false)
        .into_iter()
        .map(|x| 1.0 / (1.0 + (-x).exp()))
        .collect()
}

fn best(scores: &[f64]) -> Option<usize> {
    (0..scores.len()).reduce(|a, b| if scores[b] > scores[a] { b } else { a })
}

impl Model {
    fn new(method: &Ranked, history: &History, learned: Option<&serde_json::Value>) -> Self {
        let index = Index::train(method.name(), method.version(), history, true);
        let learned: Learned = learned
            .and_then(|l| Learned::deserialize(l).ok())
            .unwrap_or_default();
        let rankers = Label::ALL
            .into_iter()
            .filter_map(|l| {
                let s = learned.labels.get(l.as_str())?;
                let trees = GradientBooster::from_json(&s.trees).ok()?;
                let curve = Curve {
                    steps: s.curve.clone(),
                };
                Some((l, Ranker { trees, curve }))
            })
            .collect();
        let mut identity = index.identity.clone();
        identity.details["ranker"] = learned.snapshot.into();
        let mut by_account: HashMap<Uuid, Vec<u32>> = HashMap::new();
        for (i, e) in (0..).zip(&index.ex) {
            by_account.entry(e.account).or_default().push(i);
        }
        let names = history
            .names
            .iter()
            .map(|(id, name)| (*id, normalize::key(name)))
            .filter(|(id, name)| {
                name.len() >= NAME && index.by_counterparty.contains_key(&Value::Id(*id))
            })
            .map(|(id, name)| (id, format!(" {name} ")))
            .collect();
        Self {
            index,
            rankers,
            identity,
            names,
            by_account,
        }
    }

    fn ex(&self, i: u32) -> &Ex {
        &self.index.ex[i as usize]
    }

    fn retrieve(&self, q: &Query) -> Found {
        // Those that agree with what's settled; if none does, all.
        let mut near = self.index.near(q, NEAR, NEAR_SIMILARITY, |e| q.admits(e));
        if near.is_empty() {
            near = self.index.near(q, NEAR, NEAR_SIMILARITY, |_| true);
        }
        let latest = |of: Option<&Vec<u32>>, n: usize, keep: &dyn Fn(&Ex) -> bool| -> Vec<u32> {
            of.into_iter()
                .flatten()
                .rev()
                .copied()
                .filter(|i| {
                    let e = self.ex(*i);
                    q.sees(e) && q.admits(e) && keep(e)
                })
                .take(n)
                .collect()
        };
        let text = format!(" {} ", q.key);
        let of_account = q.account.and_then(|a| self.by_account.get(&a));
        let year = q.date - Duration::days(365);
        Found {
            near,
            same: latest(self.index.alias.get(q.key), SAME_TEXT, &|_| true),
            amount: latest(
                self.index.by_amount.get(&q.amount.normalize()),
                SAME_AMOUNT,
                &|e| q.account.is_none_or(|a| a == e.account),
            ),
            named: self
                .names
                .iter()
                .filter(|(_, name)| text.contains(name.as_str()))
                .map(|(id, _)| *id)
                .collect(),
            recent: of_account
                .into_iter()
                .flatten()
                .rev()
                .copied()
                .skip_while(|i| !q.sees(self.ex(*i)))
                .take_while(|i| self.ex(*i).date >= year)
                .filter(|i| q.sees(self.ex(*i)))
                .collect(),
        }
    }

    /// The counterparty the rest is guessed by: the settled one, else the
    /// one its neighbors weigh most for.
    fn likely_counterparty(&self, q: &Query, found: &Found) -> Option<Value> {
        if let Some(c) = q.facts.counterparty {
            return Some(c);
        }
        let mut by: Vec<(Value, f32)> = Vec::new();
        for (i, w, _) in found.near.iter().take(K) {
            let v = self.ex(*i).labels.counterparty;
            match by.iter_mut().find(|b| b.0 == v) {
                Some(b) => b.1 += w,
                None => by.push((v, *w)),
            }
        }
        by.into_iter()
            .reduce(|a, b| if b.1 > a.1 { b } else { a })
            .map(|b| b.0)
    }

    /// A label's candidates, with what's known of each.
    fn candidates(&self, q: &Query, due: &[Due], found: &Found, label: Label) -> Vec<Candidate> {
        let value = |i: u32| q.labels(self.ex(i)).get(label);
        let theirs: Vec<u32> = match (label, self.likely_counterparty(q, found)) {
            (Label::Counterparty, _) | (_, None | Some(Value::None)) => Vec::new(),
            (_, Some(c)) => self
                .index
                .by_counterparty
                .get(&c)
                .into_iter()
                .flatten()
                .rev()
                .copied()
                .filter(|i| q.sees(self.ex(*i)))
                .take(THEIRS)
                .collect(),
        };
        let mut usual: HashMap<Value, u32> = HashMap::new();
        for i in &found.recent {
            *usual.entry(value(*i)).or_default() += 1;
        }

        // The distinct values, those found the surest way first.
        let mut values: Vec<Value> = Vec::new();
        let mut seen: HashSet<Value> = HashSet::new();
        let mut add = |v: Value| {
            if seen.insert(v) {
                values.push(v);
            }
        };
        match label {
            Label::Recurring => {
                for d in due {
                    add(Value::Id(d.recurring));
                }
                add(Value::None);
            }
            _ => {
                if label == Label::Counterparty {
                    for a in &q.candidates {
                        add(Value::Account(*a));
                    }
                }
                for i in found
                    .same
                    .iter()
                    .chain(found.near.iter().map(|n| &n.0))
                    .chain(&theirs)
                    .chain(&found.amount)
                {
                    add(value(*i));
                }
                if label == Label::Counterparty {
                    for id in &found.named {
                        add(Value::Id(*id));
                    }
                } else {
                    let mut often: Vec<(Value, u32)> =
                        usual.iter().map(|(v, n)| (*v, *n)).collect();
                    often.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                    for (v, _) in often {
                        add(v);
                    }
                }
                values.truncate(CANDIDATES);
            }
        }

        let weight = |n: usize, of: Option<Value>| -> f64 {
            found
                .near
                .iter()
                .take(n)
                .filter(|(i, _, s)| {
                    (n > K || *s >= MIN_SIMILARITY) && of.is_none_or(|v| value(*i) == v)
                })
                .map(|n| f64::from(n.1))
                .sum()
        };
        let (total, wide) = (weight(K, None) + f64::from(PRIOR), weight(NEAR, None));
        let mut out: Vec<Candidate> = values
            .into_iter()
            .map(|v| {
                let near: Vec<&(u32, f32, f32)> =
                    found.near.iter().filter(|n| value(n.0) == v).collect();
                let count = |of: &[u32]| of.iter().filter(|i| value(**i) == v).count() as f64;
                let theirs_with: Vec<u32> =
                    theirs.iter().copied().filter(|i| value(*i) == v).collect();
                let last = found
                    .near
                    .iter()
                    .map(|n| n.0)
                    .chain(theirs.iter().copied())
                    .chain(found.amount.iter().copied())
                    .filter(|i| value(*i) == v)
                    .map(|i| self.ex(i).date)
                    .max();
                let on_account = |i: &u32| q.account == Some(self.ex(*i).account);
                let paid = due.iter().find(|d| Value::Id(d.recurring) == v);
                let named = match v {
                    Value::Id(id) if label == Label::Counterparty => found.named.contains(&id),
                    _ => false,
                };
                let flag = |b: bool| if b { 1.0 } else { 0.0 };
                let known = [
                    // How alike the texts are.
                    f64::from(near.iter().map(|n| n.2).fold(0.0, f32::max)),
                    near.iter().take(3).map(|n| f64::from(n.2)).sum::<f64>() / 3.0,
                    // Its part of the vote, close and wide.
                    weight(K, Some(v)) / total,
                    share(weight(NEAR, Some(v)), wide),
                    0.0,
                    // The same text before: how often this, how many in a row,
                    // and how many there are.
                    share(count(&found.same), found.same.len() as f64),
                    found.same.iter().take_while(|i| value(**i) == v).count() as f64,
                    found.same.len() as f64,
                    // How recent.
                    last.map_or(f64::NAN, |d| days(d, q.date)),
                    // The amount.
                    smallest(near.iter().map(|n| apart(self.ex(n.0).amount, q.amount))),
                    share(count(&found.amount), found.amount.len() as f64),
                    apart(q.amount, Decimal::ZERO),
                    // On this account, and in this direction.
                    share(
                        near.iter().filter(|n| on_account(&n.0)).count() as f64,
                        near.len() as f64,
                    ),
                    share(
                        near.iter()
                            .filter(|n| {
                                self.ex(n.0).amount.is_sign_negative()
                                    == q.amount.is_sign_negative()
                            })
                            .count() as f64,
                        near.len() as f64,
                    ),
                    share(
                        f64::from(usual.get(&v).copied().unwrap_or(0)),
                        found.recent.len() as f64,
                    ),
                    // With the likely counterparty: how often, on this
                    // account, last, and for how much.
                    share(theirs_with.len() as f64, theirs.len() as f64),
                    share(
                        theirs_with.iter().filter(|i| on_account(i)).count() as f64,
                        theirs.iter().filter(|i| on_account(i)).count() as f64,
                    ),
                    theirs.first().map_or(f64::NAN, |i| flag(value(*i) == v)),
                    smallest(
                        theirs_with
                            .iter()
                            .map(|i| apart(self.ex(*i).amount, q.amount)),
                    ),
                    // Of the five of theirs nearest in amount.
                    {
                        let mut by: Vec<(f64, bool)> = theirs
                            .iter()
                            .map(|i| (apart(self.ex(*i).amount, q.amount), value(*i) == v))
                            .collect();
                        by.sort_by(|a, b| a.0.total_cmp(&b.0));
                        by.truncate(5);
                        share(by.iter().filter(|b| b.1).count() as f64, by.len() as f64)
                    },
                    // What it is.
                    match v {
                        Value::None => 0.0,
                        Value::Id(_) => 1.0,
                        Value::Account(_) => 2.0,
                    },
                    flag(v.account().is_some_and(|a| q.candidates.contains(&a))),
                    flag(!q.candidates.is_empty()),
                    flag(named),
                    // What's due.
                    paid.map_or(f64::NAN, |d| apart(d.expected, q.amount)),
                    paid.map_or(f64::NAN, |d| (q.date - d.date).whole_days() as f64),
                    due.len() as f64,
                ];
                let like = near
                    .first()
                    .map(|n| n.0)
                    .or_else(|| theirs_with.first().copied())
                    .or_else(|| found.amount.iter().copied().find(|i| value(*i) == v));
                Candidate {
                    value: v,
                    like,
                    known,
                }
            })
            .collect();
        // How far ahead of the others its part of the vote is.
        let votes: Vec<f64> = out.iter().map(|c| c.known[VOTE]).collect();
        for (i, c) in out.iter_mut().enumerate() {
            let other = votes
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, v)| *v)
                .fold(0.0, f64::max);
            c.known[AHEAD] = votes[i] - other;
        }
        out
    }

    /// Trains a ranker for each label with enough history, on the latest
    /// transactions, each seeing only the ones before its day.
    fn learn(&self, recurring: &[suggest::Recurring]) -> Learned {
        let mut samples: BTreeMap<Label, Samples> = BTreeMap::new();
        let from = self.index.ex.len().saturating_sub(TRAINING_ROWS);
        for (i, e) in self.index.ex.iter().enumerate().skip(from) {
            let due = suggest::due(recurring, None, e.date, e.amount, Some(e.transaction));
            let q = Query {
                account: Some(e.account),
                owner: e.owner,
                date: e.date,
                amount: e.amount,
                key: &e.key,
                facts: Facts::default(),
                candidates: self.index.candidates_of(i),
                due: due.iter().map(|d| d.recurring).collect(),
                before: Some(e.date),
                skip: None,
            };
            let found = self.retrieve(&q);
            // A transfer's other labels don't apply.
            let transfer = !labeled(
                &self.index.account_list,
                Some(e.account),
                e.amount,
                e.labels.counterparty,
            );
            for l in Label::ALL {
                if transfer && l != Label::Counterparty || l == Label::Recurring && due.is_empty() {
                    continue;
                }
                let truth = e.labels.get(l);
                let all = self.candidates(&q, &due, &found, l);
                if all.is_empty() {
                    continue;
                }
                let s = samples.entry(l).or_default();
                for c in all {
                    s.known.push(c.known);
                    s.right.push(c.value == truth);
                }
                s.ends.push(s.known.len());
            }
        }
        let labels = samples
            .into_iter()
            .filter(|(_, s)| s.ends.len() >= LEAST_ROWS)
            .filter_map(|(l, s)| {
                let older = s.ends.len() * 3 / 4;
                let curve = Curve::fit(s.tops(&s.fit(older)?, older));
                let trees = s.fit(s.ends.len())?.json_dump().ok()?;
                let curve = curve.steps;
                Some((l.as_str().to_owned(), Stored { trees, curve }))
            })
            .collect();
        Learned {
            snapshot: self.index.identity.details["snapshot"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            labels,
        }
    }

    /// How often a row's right value was among its candidates, for each label
    /// asked: what the ranker can't do better than.
    pub fn retrieved(&self, row: &Row, label: Label, truth: Value) -> bool {
        let key = self.index.key(row);
        let q = self.index.query(row, &key);
        let found = self.retrieve(&q);
        self.candidates(&q, &row.due, &found, label)
            .iter()
            .any(|c| c.value == truth)
    }

    /// The first choice.
    fn guess(&self, q: &Query, due: &[Due], found: &Found, label: Label) -> Option<Guess<Value>> {
        let ranker = self.rankers.get(&label)?;
        let all = self.candidates(q, due, found, label);
        let known: Vec<[f64; FEATURES]> = all.iter().map(|c| c.known).collect();
        let scores = score(&ranker.trees, &known);
        let i = best(&scores)?;
        let c = &all[i];
        Some(Guess {
            value: c.value,
            confidence: ranker.curve.apply(scores[i] as f32),
            reason: match c.like {
                Some(e) => {
                    let e = self.ex(e);
                    format!("like {} “{}”", e.date, e.shown)
                }
                None if due.iter().any(|d| Value::Id(d.recurring) == c.value) => {
                    "due around then".to_owned()
                }
                None => "usual on this account".to_owned(),
            },
        })
    }
}

impl Suggester for Model {
    fn identity(&self) -> &Identity {
        &self.identity
    }

    fn labels(&self, rows: &[Row]) -> Vec<Proposal> {
        if self.rankers.is_empty() {
            return self.index.labels(rows);
        }
        rows.iter()
            .map(|r| {
                let key = self.index.key(r);
                let q = self.index.query(r, &key);
                let found = self.retrieve(&q);
                let mut p = Proposal::default();
                for l in Label::ALL {
                    if r.facts.get(l).is_none() && self.rankers.contains_key(&l) {
                        p.set(l, self.guess(&q, &r.due, &found, l));
                    }
                }
                if Label::ALL.iter().any(|l| !self.rankers.contains_key(l)) {
                    let voted = self.index.labels(std::slice::from_ref(r)).remove(0);
                    for l in Label::ALL {
                        if !self.rankers.contains_key(&l) {
                            p.set(l, voted.get(l).cloned());
                        }
                    }
                }
                p
            })
            .collect()
    }

    fn account(&self, statement: &Statement) -> Option<Guess<Uuid>> {
        self.index.account(statement)
    }

    fn similar(&self, row: &Row, n: usize) -> Vec<Uuid> {
        self.index.similar(row, n)
    }

    fn likeliest(&self, row: &Row, n: usize) -> Vec<(Label, Vec<(Value, u16)>)> {
        let mut out = self.index.likeliest(row, n);
        let key = normalize::key(row.text());
        let q = self.index.query(row, &key);
        let found = self.retrieve(&q);
        for (label, ranker) in &self.rankers {
            out.retain(|o| o.0 != *label);
            if row.facts.get(*label).is_some() {
                continue;
            }
            let all = self.candidates(&q, &row.due, &found, *label);
            let known: Vec<[f64; FEATURES]> = all.iter().map(|c| c.known).collect();
            let scores = score(&ranker.trees, &known);
            // Each is scored on its own; only one is right.
            let total = scores.iter().sum::<f64>().max(1.0);
            let mut top: Vec<(Value, u16)> = all
                .iter()
                .zip(scores)
                .map(|(c, s)| (c.value, (s / total * 1000.0).round() as u16))
                .collect();
            top.sort_by_key(|t| std::cmp::Reverse(t.1));
            top.truncate(n);
            if !top.is_empty() {
                out.push((*label, top));
            }
        }
        out.sort_by_key(|o| o.0);
        out
    }
}

#[cfg(test)]
mod tests;
