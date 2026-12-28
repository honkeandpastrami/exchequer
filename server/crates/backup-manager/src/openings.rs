//! Restoring from the cloud takes a passkey, and those work in a browser only.
//! So the restore, at a terminal, prints a link to a page and waits here for
//! the secret the page sends. One at a time, in memory.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use backup_client::Opening;
use tokio::sync::Notify;

use crate::Manager;

/// How long the link works.
pub const LIFE: Duration = Duration::from_secs(15 * 60);
/// The longest one request waits.
const WAIT: Duration = Duration::from_secs(25);

#[derive(Default)]
pub struct Openings {
    now: Mutex<Option<(Opening, Instant)>>,
    answered: Notify,
}

impl Openings {
    fn start(&self) -> Opening {
        let opening = Opening {
            code: code(),
            secret: None,
        };
        *self.now.lock().expect("not poisoned") = Some((opening.clone(), Instant::now()));
        opening
    }

    fn find(&self, code: &str) -> Option<Opening> {
        let now = self.now.lock().expect("not poisoned");
        now.as_ref()
            .filter(|(o, since)| o.code == code && since.elapsed() < LIFE)
            .map(|(o, _)| o.clone())
    }

    /// Only the first answer counts.
    fn answer(&self, answer: Opening) -> bool {
        let waiting = self.find(&answer.code).is_some_and(|o| o.secret.is_none());
        if waiting && let Some((o, _)) = &mut *self.now.lock().expect("not poisoned") {
            o.secret = answer.secret;
            self.answered.notify_one();
        }
        waiting
    }
}

/// 256 random bits: nobody guesses it.
fn code() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn start(State(m): State<Arc<Manager>>) -> Json<Opening> {
    Json(m.openings.start())
}

pub async fn wait(State(m): State<Arc<Manager>>, Json(o): Json<Opening>) -> Json<Option<Opening>> {
    if m.openings.find(&o.code).is_some_and(|o| o.secret.is_none()) {
        let _ = tokio::time::timeout(WAIT, m.openings.answered.notified()).await;
    }
    let found = m.openings.find(&o.code);
    if found.as_ref().is_some_and(|o| o.secret.is_some()) {
        *m.openings.now.lock().expect("not poisoned") = None;
    }
    Json(found)
}

pub async fn answer(State(m): State<Arc<Manager>>, Json(o): Json<Opening>) -> Json<bool> {
    Json(o.secret.is_some() && m.openings.answer(o))
}
