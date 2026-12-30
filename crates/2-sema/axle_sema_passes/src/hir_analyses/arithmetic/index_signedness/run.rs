//! The pass body: per function, the non-negative locals, then the stamped
//! index and range signedness.

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;

use super::window_seed::WindowNonneg;
use super::{nonneg, stamp};
use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// Entry point — run the per-function two-pass analysis.
///
/// The non-negative-local set is also stamped on the function
/// ([`axle_hir::program::HirFunction::nonneg_locals`]) for the program's
/// fingerprint; the analyses read the fuller witness, `relational::proven_nonneg_locals`. The
/// bounded slots proven by their window feed the index stamp only, not that set.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        let nonneg_set = nonneg::compute_nonneg_locals(&f.body);
        let windows = WindowNonneg::of(f);
        stamp::stamp_block(&mut f.body, &nonneg_set, &windows);
        f.set_nonneg_locals(nonneg_set);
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
pub(super) fn literal_nonneg(expr: &HirExpr) -> bool {
    literal_proves_nonneg(expr).is_some()
}
