//! The API's suggestion parameters: how much one evaluation covers. What each
//! level suggests is tuned in its own crate's `params`.

/// Months one evaluation covers, unless it's told how many.
pub const EVALUATION_MONTHS: u8 = 6;
pub const EVALUATION_MOST_MONTHS: u8 = 24;
