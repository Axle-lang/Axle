//! The offsets past the reference index that one iteration of a prechecked
//! group of accesses reaches.

use serde::{Deserialize, Serialize};

/// The literal offsets `[lo, hi]` past the reference index one iteration of
/// the group reaches, `0 ≤ lo ≤ hi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HirPrecheckWindow {
    /// The smallest offset an iteration reaches.
    pub lo: i64,
    /// The largest offset an iteration reaches.
    pub hi: i64,
}
