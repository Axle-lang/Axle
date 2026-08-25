//! The spelling the codebase is actually written in.
//!
//! Not one of these names ends where a word boundary would put it, which is
//! how the gate read them as absent: `\bHirExpr\b` does not match
//! `HirExprKind`, and the `Kind` forms outnumber the bare ones.

/// A kernel signature naming four Axle domain types.
pub fn widen(e: &HirExprKind, s: &HirStmtKind, f: &HirFunction, b: &HirBlock) -> u32 {
    0
}
