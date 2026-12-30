//! Remote AI: a decision model, asked
//! multiple-choice questions whose options are the ledger's own values, as
//! a [`suggest::Suggester`]. It runs after local AI, so it's asked
//! only about what that left unsure, with what it settled as facts.
//!
//! What it's shown is computed from the ledger on each request
//! ([`context`]): the row, its account and how that's used, the most similar
//! past transactions (from the level before, [`Suggester::similar`]), and each
//! option described by how it's been used. From version 5 of the questions,
//! also the likeliest values ([`Suggester::likeliest`]), how the merchant's
//! were labeled, and wrong suggestions. Never an identifier: bank texts go
//! normalized (runs of 5+ digits replaced), account numbers as their last
//! four only.
//!
//! The questions are versioned ([`QUESTIONS`]): a change of wording,
//! options or state is a new version, recorded with every suggestion and
//! compared with the one in use before it replaces it
//! ([`suggest::evaluation`]).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use external_calls::decision::{Decide, Decision, Error, Question};
use rust_decimal::Decimal;
use suggest::{Guess, History, Identity, Kind, Proposal, Row, Statement, Suggester, Value};
use uuid::Uuid;

mod context;
pub mod params;
mod prompts;
#[cfg(test)]
mod tests;

pub use context::{AccountInfo, Catalog, PartyInfo, bank_fields};
use context::{Context, Options};

/// Every version of the questions (their wording, options and state);
/// [`params::IN_USE`] is the one in use.
pub const QUESTIONS: [u32; 2] = [4, 5];

/// The configured service.
pub struct Remote {
    decide: Arc<dyn Decide>,
    concurrency: usize,
}

impl Remote {
    /// `concurrency`: requests in flight at once.
    #[must_use]
    pub fn new(decide: Arc<dyn Decide>, concurrency: usize) -> Self {
        Self {
            decide,
            concurrency: concurrency.max(1),
        }
    }

    /// The same, but asking what `wrap` makes of the service.
    #[must_use]
    pub fn through(&self, wrap: impl FnOnce(Arc<dyn Decide>) -> Arc<dyn Decide>) -> Self {
        Self::new(wrap(self.decide.clone()), self.concurrency)
    }

    /// A suggester for the ledger as it is: `history` and `catalog` describe
    /// it, `evidence` (the level before, usually local AI) finds each row's
    /// similar past transactions, `questions` is one of [`QUESTIONS`].
    #[must_use]
    pub fn level(
        &self,
        history: &History,
        catalog: &Catalog,
        evidence: Option<Arc<dyn Suggester>>,
        questions: u32,
    ) -> Level {
        let deployment = self.decide.deployment().to_owned();
        Level {
            decide: self.decide.clone(),
            concurrency: self.concurrency,
            questions,
            context: Context::new(history, catalog, questions),
            evidence,
            fallback: identity(&deployment, &deployment, questions),
            identity: OnceLock::new(),
            stopped: AtomicBool::new(false),
        }
    }
}

fn identity(deployment: &str, model: &str, questions: u32) -> Identity {
    Identity {
        kind: Kind::Remote,
        name: model.to_owned(),
        version: format!("q{questions}"),
        details: serde_json::json!({
            "provider": "azure-foundry",
            "deployment": deployment,
            "model": model,
            "questions": questions,
        }),
    }
}

/// What a guess says for itself: the model, and how sure it is, per mille.
#[must_use]
pub fn reason(model: &str, confidence: u16) -> String {
    format!("{model}: {:.2}", Decimal::new(i64::from(confidence), 3))
}

/// The remote level, for one state of the ledger.
pub struct Level {
    decide: Arc<dyn Decide>,
    concurrency: usize,
    questions: u32,
    context: Context,
    evidence: Option<Arc<dyn Suggester>>,
    /// Until the service has named its model.
    fallback: Identity,
    identity: OnceLock<Identity>,
    /// Set when the service can't be used at all (a bad key, a wrong
    /// endpoint, unreachable): nothing more is asked.
    stopped: AtomicBool,
}

/// What became of one request.
enum Outcome {
    Answered(Decision),
    /// Nothing to ask.
    Skipped,
    /// The service refused this one (a filter); it steps aside for it.
    Refused,
    /// The service failed; nothing more is asked.
    Failed,
}

impl Level {
    /// How many rows are asked about at once.
    #[must_use]
    pub fn concurrency(&self) -> usize {
        self.concurrency
    }

    /// Whether the service failed: this level asks it nothing more.
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    fn ask(&self, state: &serde_json::Value, questions: &[Question]) -> Outcome {
        if questions.is_empty() || self.stopped.load(Ordering::Relaxed) {
            return Outcome::Skipped;
        }
        match self.decide.decide(state, questions) {
            Ok(d) => {
                let model = if d.model.is_empty() {
                    self.decide.deployment()
                } else {
                    &d.model
                };
                self.identity
                    .get_or_init(|| identity(self.decide.deployment(), model, self.questions));
                Outcome::Answered(d)
            }
            Err(e @ Error::Refused { .. }) => {
                tracing::warn!(error = %e, "remote AI: a request was refused; it steps aside for it");
                Outcome::Refused
            }
            Err(e) => {
                if !self.stopped.swap(true, Ordering::Relaxed) {
                    tracing::warn!(error = %e, "remote AI failed; it's skipped for the rest of this request");
                }
                Outcome::Failed
            }
        }
    }

    /// The guess an answer makes, if any: an option that stands for a value,
    /// with its probability.
    fn guess<T: Clone>(
        &self,
        d: &Decision,
        q: &Question,
        values: &[(String, T)],
    ) -> Option<Guess<T>> {
        let a = d.answers.get(&q.name)?;
        let value = values.iter().find(|(k, _)| *k == a.choice)?.1.clone();
        let confidence = a.confidence();
        Some(Guess {
            value,
            confidence,
            reason: reason(&self.identity().name, confidence),
        })
    }

    fn row(&self, row: &Row) -> (Proposal, Outcome) {
        let evidence = self
            .evidence
            .as_ref()
            .map(|e| self.context.evidence(e.as_ref(), row))
            .unwrap_or_default();
        let (state, asked) = self.context.row(row, &evidence);
        let questions: Vec<Question> = asked.iter().map(|(_, o)| o.question.clone()).collect();
        let outcome = self.ask(&state, &questions);
        let mut p = Proposal::default();
        if let Outcome::Answered(d) = &outcome {
            for (label, o) in &asked {
                p.set(*label, self.guess::<Value>(d, &o.question, &o.values));
            }
        }
        (p, outcome)
    }
}

impl Suggester for Level {
    fn identity(&self) -> &Identity {
        self.identity.get().unwrap_or(&self.fallback)
    }

    fn labels(&self, rows: &[Row]) -> Vec<Proposal> {
        let next = AtomicUsize::new(0);
        let done: Mutex<Vec<(usize, Proposal, Outcome)>> = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..self.concurrency.min(rows.len()) {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(r) = rows.get(i) else { break };
                        let (p, o) = self.row(r);
                        if let Ok(mut d) = done.lock() {
                            d.push((i, p, o));
                        }
                    }
                });
            }
        });
        let mut done = done.into_inner().unwrap_or_default();
        done.sort_by_key(|d| d.0);
        let count = |f: fn(&Outcome) -> bool| done.iter().filter(|d| f(&d.2)).count();
        let (answered, refused, failed) = (
            count(|o| matches!(o, Outcome::Answered(_))),
            count(|o| matches!(o, Outcome::Refused)),
            count(|o| matches!(o, Outcome::Failed)),
        );
        if answered + refused + failed > 0 {
            tracing::info!(rows = rows.len(), answered, refused, failed, "remote AI");
        }
        let mut out = vec![Proposal::default(); rows.len()];
        for (i, p, _) in done {
            out[i] = p;
        }
        out
    }

    fn account(&self, statement: &Statement) -> Option<Guess<Uuid>> {
        let (state, Options { question, values }) = self.context.statement(statement)?;
        match self.ask(&state, std::slice::from_ref(&question)) {
            Outcome::Answered(d) => self.guess(&d, &question, &values),
            _ => None,
        }
    }
}
