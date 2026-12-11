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
//! `BoundsCheckPolicy::Elided`, stamped as the range pass's proof and written
//! through the access's door: a missed proof leaves the conservative `Checked`
//! in place, so an un-run pass costs guards and never safety.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirLValue};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use crate::hir_analyses::nonneg_facts::{interval_fits_index, SRC_RANGE};
use crate::hir_analyses::range::env::Env;
use crate::hir_analyses::range::eval::eval;
use crate::hir_analyses::range::{RangeCtx, RangeMode};

/// Descend an assignment target: stamp nested index write sites and apply
/// any embedded write in a `Field` / `Index` / `Deref` receiver path.
pub(crate) fn stamp_lvalue(ctx: &RangeCtx, env: &mut Env, lv: &mut HirLValue, mode: RangeMode) {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => {
            eval(ctx, env, receiver, mode);
        }
        HirLValue::Index {
            receiver,
            idx,
            len_source,
            ..
        } => {
            eval(ctx, env, receiver, mode);
            let idx_iv = eval(ctx, env, idx, mode);
            if !mode.stamps() {
                return;
            }
            ctx.mark_operand_if_nonneg(idx.id, idx_iv);
            if let Some(verdict) = maybe_elide(receiver, idx_iv, *len_source) {
                lv.set_index_check(verdict);
            }
        }
        HirLValue::Deref(inner) => {
            eval(ctx, env, inner, mode);
        }
    }
}

/// The elision of the bounds check when `idx` is provably contained in `[0, N)`
/// of the constant length `N` sema stamped on the access, for the caller to
/// write through the access's door. Only ever answers `Elided` (never
/// `Checked`) — a missed proof leaves the conservative default in place.
/// Discharged as the obligation it is, off `idx` deposited into the single
/// reader: an empty `idx` sits inside every `[0, N)` as a lattice reading, and a
/// write unguarded on that reading is not a trade this can take.
///
/// `N` comes from [`HirLenSource`], the field codegen dispatches its guard on,
/// so proving `idx < N` bounds the very allocation the `inbounds` GEP is built
/// against — read, not re-derived from the receiver's shape (CONV-001). A
/// `Header` length is a runtime value this engine has no numeral for, and an
/// `Unknown` one is no length at all; both decline.
#[must_use]
pub(crate) fn maybe_elide(
    receiver: &HirExpr,
    idx: Interval,
    len_source: HirLenSource,
) -> Option<Stamped<BoundsCheckPolicy>> {
    // Recorded on every path, and the two refusals are deliberately distinct:
    // an unknown length and an index too wide send a reader to opposite ends of
    // their program. Without them a surviving check says only that the interval
    // engine did not conclude, which is what the check already said.
    let HirLenSource::Const(n) = len_source else {
        note(
            receiver.id,
            Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
            "the receiver has no constant length this engine can read".to_string(),
        );
        return None;
    };
    if !interval_fits_index(idx, i128::from(n), SRC_RANGE) {
        note(
            receiver.id,
            Outcome::Declined(Blocker::OperandIntervalTooWide),
            format!("index in {idx:?} is not contained in [0, {n})"),
        );
        return None;
    }
    note(
        receiver.id,
        Outcome::Applied(Reason::StaticRangeBelowLength),
        format!("index in {idx:?}, length {n}"),
    );
    Some(Stamped::new(
        BoundsCheckPolicy::Elided,
        PassId::Range,
        Reason::StaticRangeBelowLength,
    ))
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
