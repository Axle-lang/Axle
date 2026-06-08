//! HIR-mutating passes — phase 2 transforms that fold constants,
//! promote stack allocations, inline trivial helpers, classify
//! parameter / local slot kinds. Each pass mutates the `HirProgram`
//! in place and runs after the lower / sema-check phase.

pub mod abs_idiom;
pub mod array_idioms;
pub mod auto_vectorize;
pub mod const_fold;
pub mod cse;
pub mod dce;
pub mod drop_insertion;
pub mod escape;
pub mod inline_trivial;
pub mod licm;
pub mod monotonic_break;
pub mod peephole;
pub mod pipeline;
pub mod refcount_balance;
pub mod return_widening;
pub mod self_tail_call;
pub mod slot_class;
pub mod strength_reduce;
pub mod uninit_alloc;

use axle_hir::HirLocal;

/// The next collision-free `LocalId.0` for a pass that mints a temporary:
/// one past the current maximum (`locals` is neither sorted nor gap-free),
/// `0` for an empty table, saturating at the `u32` ceiling (unreachable
/// for real programs). Shared by the temp-minting passes (`cse`,
/// `self_tail_call`, `drop_insertion`).
pub(crate) fn next_local_id(locals: &[HirLocal]) -> u32 {
    locals
        .iter()
        .map(|l| l.id.0)
        .max()
        .map_or(0, |m| m.saturating_add(1))
}
