//! Places, and the one rule that decides an index's bounds check.
//!
//! [`super::eval`] answers what an expression's *value* is. A place produces no
//! value — an addressing walk whose only output is a stamp — so [`stamp_lvalue`]
//! sits here rather than as one more arm of the value evaluator.
//!
//! [`maybe_elide`] sits here for the opposite reason: it belongs to **neither**
//! side alone. An `arr[i]` read decides its check in `eval`'s `Index` arm and an
//! `arr[i] = v` write decides it in the walk below, and the two must be decided
//! by the same rule or a read and the write beside it could disagree. Keeping the
//! rule in one place, called from both, is what makes that impossible rather than
//! merely intended.
//!
//! Like every writer in the pass, both only ever write
//! `BoundsCheckPolicy::Elided`: a missed proof leaves the conservative `Checked`
//! in place, so an un-run pass costs guards and never safety.

use crate::hir_analyses::nonneg_facts::{interval_fits_index, SRC_RANGE};
use crate::hir_analyses::range::env::{receiver_static_len, Env};
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::RangeCtx;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::{BoundsCheckPolicy, HirExpr, HirLValue, HirNodeId, Reason};
use axle_sema_kernel::interval::Interval;

/// Descend an assignment target: stamp nested index write sites and apply
/// any embedded write in a `Field` / `Index` / `Deref` receiver path.
pub(crate) fn stamp_lvalue(ctx: &RangeCtx, env: &mut Env, lv: &mut HirLValue, stamp: bool) {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => {
            eval(ctx, env, receiver, stamp);
        }
        HirLValue::Index {
            receiver,
            idx,
            check,
            ..
        } => {
            eval(ctx, env, receiver, stamp);
            let idx_iv = eval(ctx, env, idx, stamp);
            if stamp {
                maybe_elide(ctx, receiver, idx_iv, check);
            }
        }
        HirLValue::Deref(inner) => {
            eval(ctx, env, inner, stamp);
        }
    }
}

/// Elide the bounds check when `idx` is provably contained in `[0, N)` of
/// the receiver's static length `N`. Only ever writes `Elided` (never
/// `Checked`) — a missed proof leaves the conservative default in place.
/// Discharged as the obligation it is, off `idx` deposited into the single
/// reader: an empty `idx` sits inside every `[0, N)` as a lattice reading, and a
/// write unguarded on that reading is not a trade this can take.
pub(crate) fn maybe_elide(
    ctx: &RangeCtx,
    receiver: &HirExpr,
    idx: Interval,
    check: &mut BoundsCheckPolicy,
) {
    // Recorded on every path, and the two refusals are deliberately distinct:
    // an unknown length and an index too wide send a reader to opposite ends of
    // their program. Without them a surviving check says only that the interval
    // engine did not conclude, which is what the check already said.
    let Some(n) = receiver_static_len(ctx, receiver) else {
        note(
            receiver.id,
            Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
            "the receiver has no length this engine can read".to_string(),
        );
        return;
    };
    if interval_fits_index(idx, i128::from(n), SRC_RANGE) {
        *check = BoundsCheckPolicy::Elided;
        note(
            receiver.id,
            Outcome::Applied(Reason::StaticRangeBelowLength),
            format!("index in {idx:?}, length {n}"),
        );
    } else {
        note(
            receiver.id,
            Outcome::Declined(Blocker::OperandIntervalTooWide),
            format!("index in {idx:?} is not contained in [0, {n})"),
        );
    }
}

/// File the value-range engine's verdict for one access.
fn note(node: HirNodeId, outcome: Outcome, detail: String) {
    record(move || Decision {
        pass: "range",
        function: None,
        node: Some(node),
        subject: Subject::BoundsCheck,
        outcome,
        detail,
    });
}
