//! A pass described as it is.

/// Lives in `axle_common` (L1 shared constants, R-04) rather than in
/// `axle_hir` (L1 domain), so the runtime need not depend on the compiler.
/// Rejects a stale blob rather than reading it short (schema v16 onward).
pub fn stamp() {}
