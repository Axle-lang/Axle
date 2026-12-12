//! Mechanism only. The prose below names `axle_sema` deliberately: a comment
//! saying who builds on this is documentation, not a dependency, and the gate
//! must keep accepting it.

// The consumer `axle_sema` translates its `HirExpr` into these opaque ids.

/// Widen an opaque node id's bound.
pub fn widen(node: u32) -> u32 {
    node + 1
}
