//! Whether a load may be hoisted ahead of its loop: may this read-only subtree
//! run before a loop that possibly makes no trip, without aborting or faulting?
//!
//! Entry: the initialiser of a `let` in a loop body. Exit: a verdict on the
//! expression alone; whether the loop writes what it reads is
//! [`invariance::body_writes_memory`].

use axle_hir_core::verdict::ArithOverflow;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::query::Probe;

use super::invariance::{self, OverflowTraps};

/// `true` when `e` only reads memory and computes something — the wider
/// surface a *load* hoist needs. `obj.scale` (a field read over a valid
/// receiver) and `x as f64` (a cast) qualify, as do arithmetic trees built
/// from them.
///
/// An `Index` (`arr[k]`) or a `Deref` (`*p`) does **not** qualify: both can
/// trap on an invalid address — a bounds-check abort, or a null / dangling
/// raw-pointer read — and a hoist places the load unconditionally *before*
/// the loop. Ahead of a possibly-zero-trip loop, or past a leading
/// `break` / `return` / `throw` the body may take before ever reaching the
/// load, speculating a trapping load turns a clean run into an abort (or a
/// segfault for `Deref`). This is the load counterpart of the `Div` / `Mod`
/// exclusion [`invariance::is_hoistable_init`] already applies.
///
/// This says nothing about whether the loop *writes* the memory `e` reads;
/// [`invariance::body_writes_memory`] answers that, and the caller must consult it.
pub(super) fn is_hoistable_load(e: &HirExpr) -> bool {
    e.is_read_only_expr()
        && computes_something(e)
        && !invariance::contains_refused_trap(
            e,
            OverflowTraps::Refused,
            ArithOverflow::PLAIN_OPERATOR,
        )
        && !contains_trapping_load(e)
}

/// `true` when `e`'s subtree holds a load that can trap on an invalid
/// address — an `Index` (out-of-bounds bounds-check abort) or a `Deref`
/// (null / dangling raw pointer). Recursive over the whole read-only tree
/// so a trapping load buried under a field access or a cast
/// (`arr[k].scale`, `(*p) as f64`) is caught too. Field / cast / length /
/// arithmetic reads over an already-valid receiver do not trap and stay
/// hoistable.
fn contains_trapping_load(e: &HirExpr) -> bool {
    e.any_expr(|e| {
        Probe::found_when(matches!(
            e.kind,
            HirExprKind::Index(_) | HirExprKind::Deref(_)
        ))
    })
}

/// `true` when `e` is more than a bare leaf. A `let x = y` or `let x = 3`
/// costs nothing to keep in the loop, and hoisting it only churns the HIR.
fn computes_something(e: &HirExpr) -> bool {
    match e.trivial_leaf_children() {
        // An arithmetic node: it computes iff it has operands.
        Some(children) => !children.is_empty(),
        // Outside the arithmetic whitelist — a load, a cast. It computes.
        None => true,
    }
}
