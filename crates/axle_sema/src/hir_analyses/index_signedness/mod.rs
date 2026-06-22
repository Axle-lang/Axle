//! Stamp `idx_signedness` on every `HirIndexExpr` and `signedness` on
//! every `HirRangeBinary`. The per-local non-negativity set computed
//! first is the internal seed for those two stamps (also mirrored onto
//! `HirLocal::known_nonneg`); the stamps are what codegen consumes.
//!
//! Computing non-negativity here keeps the decision out of codegen:
//! codegen reads the stamped per-expression / per-range variants
//! exhaustively and holds no mutable ephemeral state ("codegen reads,
//! sema decides").
//!
//! # Propagation rule
//!
//! A local is `known_nonneg` when its declaration init is a literal
//! ≥ 0 (or it is a for-of induction over `lo..hi` whose `lo` is a
//! literal ≥ 0 — the only loop-induction form seeded) AND no later
//! write touches it. Any write — `Assign` / `Compound` / `IncDec`
//! (including one nested in a write target such as `arr[i = -1] = …`)
//! or `&local` — unconditionally demotes the local; the pass is
//! single-pass and value-flow-blind, so it never reasons about the
//! value an assignment produces.
//!
//! Anything else stays `false`. A wider non-negativity proof
//! (positive arithmetic ops, monotonic loop induction, value-aware
//! re-assignment) is out of scope for this single-pass approximation.
//!
//! The pass is split in two halves, each in its own file:
//!   * [`nonneg`] — the collector that computes the per-fn set.
//!   * [`stamp`] — the second walk that writes the variants.

mod nonneg;
mod stamp;

use axle_hir::{HirExpr, HirProgram};

/// Entry point — run the per-function two-pass analysis.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        let nonneg_set = nonneg::compute_nonneg_locals(&f.body);
        for local in f.locals.iter_mut() {
            local.known_nonneg = nonneg_set.contains(&local.id);
        }
        stamp::stamp_block(&mut f.body, &nonneg_set);
    }
}

/// `true` when `expr` is a literal integer ≥ 0. Shared by both
/// halves — `nonneg` consults it to seed `known_nonneg` from init
/// shapes, `stamp` consults it to decide the per-range signedness.
fn literal_nonneg(expr: &HirExpr) -> bool {
    expr.as_int_literal().is_some_and(|n| n >= 0)
}
