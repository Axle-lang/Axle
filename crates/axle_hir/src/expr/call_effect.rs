//! Sema-stamped per-call-site effect summary read by codegen.
//!
//! A `Call` node carries the facts codegen needs *at the call site*, so
//! codegen reads them off the node it already holds instead of consulting
//! an external `HirNodeId`-keyed program map. This is the "sema decides,
//! codegen reads" contract (CONV-001): the analysis owns the decision, the
//! field carries it, and the two cannot drift.
//!
//! Per-*function* facts (purity, termination, arena usage) are NOT here —
//! codegen reads those at the callee's declaration, keyed by its
//! `FunctionId`, never at a `Call` node. Putting them here would create a
//! field with no reader and a future drift channel.

/// Whether sema proved this call is the syntactic tail of its function.
///
/// Stamped by `axle_sema::hir_analyses::call_effects` from the
/// `tail_call` analysis's site set; codegen reads it to stamp the LLVM
/// `tail` qualifier (a hint, not `musttail`). Default `No` is the
/// conservative value before the analysis runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TailPosition {
    /// Not a recognised tail call — emit an ordinary call.
    #[default]
    No,
    /// `return f(args)` with by-value-scalar args — `tail`-qualifiable.
    Tail,
}

/// Per-call-site facts stamped on a [`HirCallExpr`](super::HirCallExpr).
///
/// Defaults to the pessimistic summary (no tail position); sema's
/// `hir_analyses::call_effects` pass overwrites it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CallEffect {
    /// Tail-position eligibility for the LLVM `tail` qualifier.
    pub tail_position: TailPosition,
}
