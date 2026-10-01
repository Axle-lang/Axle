//! Stamp `idx_signedness` on every `HirIndexExpr` and `signedness` on
//! every `HirRangeBinary`. The per-local non-negativity set computed
//! first is the internal seed for those two stamps; the per-expression
//! / per-range stamps are what codegen consumes.
//!
//! Computing non-negativity here keeps the decision out of codegen:
//! codegen reads the stamped per-expression / per-range variants
//! exhaustively and holds no mutable ephemeral state ("codegen reads,
//! sema decides").
//!
//! # Propagation rule
//!
//! A local is non-negative when its declaration init is a literal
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

/// The per-function non-negative-local set, shared with the
/// `hir_passes::strength_reduce` transform so a `Div`/`Mod` by a power of
/// two with a proven-non-negative dividend can drop to a logical shift /
/// mask. Re-exported here rather than duplicated: one proof, one producer.
pub(crate) use nonneg::compute_nonneg_locals;

use axle_hir::{HirExpr, HirProgram};

use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// Entry point — run the per-function two-pass analysis.
///
/// The non-negative-local set is **stamped** on the function
/// ([`axle_hir::HirFunction::nonneg_locals`]) as well as consumed here: three
/// later passes need the same proof, and re-walking each body to rebuild it is
/// the same answer computed four times. Later consumers read the field.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        let nonneg_set = nonneg::compute_nonneg_locals(&f.body);
        stamp::stamp_block(&mut f.body, &nonneg_set);
        f.nonneg_locals = nonneg_set;
    }
}

/// `true` when `expr` is a literal integer ≥ 0. The `nonneg`
/// collector consults it to seed the non-negative-local set from init
/// shapes; `stamp` answers a range bound through `is_nonneg`, which subsumes
/// this literal check with the unsigned type and the proven `nonneg` set.
///
/// The verdict is the one reader's ([`literal_proves_nonneg`]), not a
/// comparison written here: a literal is the narrowest deposit there is, and it
/// is read off the same store as every wider one.
fn literal_nonneg(expr: &HirExpr) -> bool {
    literal_proves_nonneg(expr).is_some()
}
