//! Stamp `idx_signedness` on every `HirIndexExpr`, `signedness` on
//! every `HirRangeBinary`, and `known_nonneg` on every `HirLocal`
//! provably ≥ 0.
//!
//! The decision was historically open-coded in codegen
//! (`mem::index::idx_is_nonneg`, `loops::range::literal_nonneg` +
//! the `BindingState::nonneg_locals` set repopulated by every
//! for-of). Moving it to sema removes the mutable ephemeral state
//! from codegen and lets codegen read the variants exhaustively
//! ("codegen reads, sema decides").
//!
//! # Propagation rule
//!
//! A local is `known_nonneg` when ALL its initialisers + assigns
//! produce a non-negative value. The current pass approximates
//! conservatively :
//!   - the for-of induction over a `lo..hi` whose `lo` is a literal
//!     ≥ 0 (matches the historic codegen path),
//!   - for-in inductions (always iterate `0..len`),
//!   - locals declared with an `IntLiteral(n)` init where `n >= 0`
//!     and no later `Assign` / `Compound` / `IncDec` / `&local`
//!     writes (single-pass approximation: any write demotes the
//!     local).
//!
//! Anything else stays `false`. Future widening (positive arithmetic
//! ops, monotonic loop induction) belongs in a follow-up.
//!
//! The pass is split in two halves, each in its own file:
//!   * [`nonneg`] — the collector that computes the per-fn set.
//!   * [`stamp`] — the second walk that writes the variants.

mod nonneg;
mod stamp;

use axle_hir::{HirExpr, HirExprKind, HirProgram};

/// Entry point — run the per-function two-pass analysis.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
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
    matches!(&expr.kind, HirExprKind::IntLiteral(n) if *n >= 0)
}
