//! Local AI's parameters: `lexical-knn-v3`'s neighbors, how
//! their circumstances weigh, and its calibration. Changing one changes
//! what the method suggests: it's then a new version of it.

/// The method in use, unless the server's configuration names another.
pub const IN_USE: &str = "lexical-knn-v3";

/// Neighbors that vote.
pub const K: usize = 15;
/// Less similar texts don't count as neighbors.
pub const MIN_SIMILARITY: f32 = 0.3;
/// Added to the votes' total weight: what a lone neighbor can't outweigh.
pub const PRIOR: f32 = 0.5;
/// The latest rows with the same text that alias memory looks at.
pub const ALIAS: usize = 5;
/// How much more a transfer to an account counts when the row has a
/// potential transfer match there.
pub const CANDIDATE: f32 = 2.0;
/// Rows of a statement that vote on its account.
pub const STATEMENT_ROWS: usize = 40;

/// How much a neighbor in another account counts: one of the same owner's,
/// and anyone else's.
pub const SAME_OWNER: f32 = 0.7;
pub const OTHER_ACCOUNT: f32 = 0.5;
/// How much a neighbor whose money went the other way counts.
pub const OPPOSITE_DIRECTION: f32 = 0.15;
/// How much more a neighbor with the same amount counts, and one of the
/// same order of magnitude.
pub const SAME_AMOUNT: f32 = 1.5;
pub const SAME_MAGNITUDE: f32 = 1.15;
/// A neighbor this many days older counts half as much.
pub const RECENCY_DAYS: f32 = 730.0;

/// Calibration: the latest labeled transactions suggested again.
pub const CALIBRATION_ROWS: usize = 2000;
/// Calibration: the latest statements (an account's month) suggested an
/// account, and how many of each one's rows vote.
pub const CALIBRATION_STATEMENTS: usize = 150;
pub const CALIBRATION_STATEMENT_ROWS: usize = 20;
/// Without calibration data, a score's confidence is the score times this,
/// per mille: well below confident.
pub const UNCALIBRATED: f32 = 500.0;

/// `ranked-v1`'s: what its retriever finds, and how its trees are trained.
pub mod ranked {
    /// Past transactions found by their text, and how alike they are at least.
    pub const NEAR: usize = 60;
    pub const NEAR_SIMILARITY: f32 = 0.15;
    /// Found by exactly the same text, and by the same amount.
    pub const SAME_TEXT: usize = 20;
    pub const SAME_AMOUNT: usize = 10;
    /// The latest of the likely counterparty's.
    pub const THEIRS: usize = 40;
    /// A counterparty's name shorter than this isn't looked for in texts.
    pub const NAME: usize = 4;
    /// Values offered to the ranker for a label.
    pub const CANDIDATES: usize = 20;

    /// The latest transactions the ranker learns from, and the fewest.
    pub const TRAINING_ROWS: usize = 3000;
    pub const LEAST_ROWS: usize = 200;
    pub const TREES: usize = 100;
    pub const DEPTH: usize = 5;
    pub const LEARNING_RATE: f32 = 0.1;
    pub const LEAF_WEIGHT: f32 = 2.0;

    /// What's known of a candidate, and where among it its part of the vote
    /// and how far that's ahead are.
    pub const FEATURES: usize = 27;
    pub const VOTE: usize = 2;
    pub const AHEAD: usize = 4;
}
