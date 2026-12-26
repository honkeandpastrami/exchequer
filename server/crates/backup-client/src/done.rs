#![expect(
    clippy::disallowed_types,
    reason = "serde's code for a flattened struct names floats; none is used"
)]

use serde::{Deserialize, Serialize};

use crate::Backup;

/// A request that worked. Managers up to 5.1 answer the [`Backup`] alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// The newest backup.
    #[serde(flatten)]
    pub backup: Backup,
    /// It was there already, and the database still holds the same data: no
    /// new one was kept.
    #[serde(default)]
    pub skipped: bool,
}
