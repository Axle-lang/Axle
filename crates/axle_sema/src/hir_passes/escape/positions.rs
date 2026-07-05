//! Canonical escape-position classifier shared by the ownership / escape
//! cluster.
//!
//! A value "escapes" its declaring frame when it is placed where it can
//! outlive the call: returned, stored into a field / array element / through a
//! pointer, retained by a callee, captured by `spawn`, or flowed out through a
//! runtime branch. Several passes classify these positions — the two escape
//! walkers (`escape::collector`, `escape::arena::escape`) and the borrow-escape
//! check (`hir_checks::ownership::borrow_escape`, E0513). This module names the
//! position set **once** so a new escape position is taught to every consumer
//! in one place.
//!
//! The load-bearing subtlety this module owns is the value-`Block` **tail**.
//! `ControlFlowRef::for_each_branch` deliberately does *not* report a
//! `Block`'s tail — a block tail is not a *runtime* branch, and the two escape
//! walkers rely on that narrower value-out set. But a value returned via a
//! `match` arm whose body is a block (`match k { _ => { b } }`) reaches that
//! block's tail as its value, so a *return-position* walk must descend it.
//! [`for_each_value_out`] is exactly `for_each_branch` plus that tail descent —
//! the single place the borrow-escape Block-tail hole is closed.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier,
//! no mutation, no diagnostics).

use axle_hir::{ControlFlowRef, HirExpr, HirLValue};

/// The kind of escape a position represents. The store kinds mirror the
/// `HirLValue` store targets; `Branch` marks a value flowed out through a
/// runtime branch or block tail (destructured further, never a leaf);
/// `InFrame` is the non-escape (a bare local / param rebind stays scoped).
#[allow(dead_code)]
// `RetainingArg` / `Spawn` are classified today by the
// escape walkers' own arms and by the upstream E0509
// spawn-capture check; they are named here so the position
// set is complete for the Wave-2b walker migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EscapeKind {
    /// Returned from the function (explicit `return` or the body-tail).
    Returned,
    /// Stored into a struct field (`obj.f = v`).
    StoredField,
    /// Stored into an array element (`arr[i] = v`).
    StoredIndex,
    /// Stored through a pointer (`*p = v`).
    StoredDeref,
    /// Passed to a call parameter the callee retains (an `own` param).
    RetainingArg,
    /// Captured by `spawn` (crosses the task boundary).
    Spawn,
    /// Flowed out as the value of a runtime branch or a value-`Block` tail.
    Branch,
    /// Stays within the current frame — not an escape.
    InFrame,
}

impl EscapeKind {
    /// The human phrasing this escape carries in a diagnostic, or `None` for a
    /// position that does not itself outlive the call (`InFrame`) or is
    /// destructured further rather than flagged (`Branch`). The store / return
    /// strings are the ones E0513 renders.
    pub(crate) fn diagnostic_via(self) -> Option<&'static str> {
        match self {
            EscapeKind::Returned => Some("returned"),
            EscapeKind::StoredField => Some("stored in a field"),
            EscapeKind::StoredIndex => Some("stored in an array element"),
            EscapeKind::StoredDeref => Some("stored through a pointer"),
            EscapeKind::RetainingArg => Some("captured by the callee"),
            EscapeKind::Spawn => Some("captured by spawn"),
            EscapeKind::Branch | EscapeKind::InFrame => None,
        }
    }
}

/// Classify the escape a store into `target` represents. A bare `Local` /
/// `Param` rebind (or an `Error` placeholder) stays inside the frame; a
/// `Field` / `Index` / `Deref` store writes through a location that outlives
/// the call.
pub(crate) fn classify_escape(target: &HirLValue) -> EscapeKind {
    match target {
        HirLValue::Field { .. } => EscapeKind::StoredField,
        HirLValue::Index { .. } => EscapeKind::StoredIndex,
        HirLValue::Deref(_) => EscapeKind::StoredDeref,
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => EscapeKind::InFrame,
    }
}

/// Invoke `f` on every sub-expression `expr` yields as a value through a
/// runtime branch **or** a value-`Block` tail, returning `true` when `expr`
/// was such a control-flow form (so the caller stops treating `expr` itself as
/// a leaf) and `false` when `expr` is an ordinary value.
///
/// This is [`ControlFlowRef::for_each_branch`] **plus** the value-`Block` tail
/// descent it omits. `for_each_branch` reports the `Ternary` / `Match` /
/// `MatchType` / `??` value-out branches but skips a `Block`'s tail; a borrow
/// returned via a `match` arm whose body is a block reaches the tail as its
/// value, so descending it here closes the E0513 Block-tail hole for every
/// consumer at once. A `Block` reports only its tail result — its statements
/// are not value-out positions.
pub(crate) fn for_each_value_out(expr: &HirExpr, mut f: impl FnMut(&HirExpr)) -> bool {
    let Some(cf) = expr.as_control_flow() else {
        return false;
    };
    cf.for_each_branch(&mut f);
    if let ControlFlowRef::Block(block) = cf {
        if let Some(tail) = &block.result {
            f(tail);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirConditional, HirExprKind, HirNodeId, HirType, LocalId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I32, kind)
    }

    /// A store into a field / index / pointer classifies as an escape and
    /// carries the E0513 phrasing; a bare local rebind stays in-frame.
    #[test]
    fn test_classify_escape_deref_store_is_stored_deref() {
        let target = HirLValue::Deref(Box::new(local(1)));
        assert_eq!(classify_escape(&target), EscapeKind::StoredDeref);
        assert_eq!(
            classify_escape(&target).diagnostic_via(),
            Some("stored through a pointer")
        );
    }

    #[test]
    fn test_classify_escape_local_store_is_in_frame() {
        let target = HirLValue::Local(LocalId::new(1));
        assert_eq!(classify_escape(&target), EscapeKind::InFrame);
        assert_eq!(classify_escape(&target).diagnostic_via(), None);
    }

    /// A non-control-flow leaf is not destructured — `for_each_value_out`
    /// reports `false` and calls `f` on nothing.
    #[test]
    fn test_for_each_value_out_leaf_reports_false() {
        let mut n = 0;
        let handled = for_each_value_out(&local(1), |_| n += 1);
        assert!(!handled);
        assert_eq!(n, 0);
    }

    /// A `Ternary` reports its two value-out branches (the condition is not a
    /// value-out position) — the existing `for_each_branch` behaviour.
    #[test]
    fn test_for_each_value_out_ternary_reports_two_branches() {
        let ternary = wrap(HirExprKind::Ternary(HirConditional {
            cond: Box::new(local(0)),
            then_expr: Box::new(local(1)),
            else_expr: Box::new(local(2)),
        }));
        let mut n = 0;
        let handled = for_each_value_out(&ternary, |_| n += 1);
        assert!(handled);
        assert_eq!(n, 2);
    }

    /// The Block-tail fix (S1-1): a value-`Block`'s tail IS reported here,
    /// unlike `ControlFlowRef::for_each_branch` which skips it. This is the
    /// exact descent a borrow returned via `match k { _ => { b } }` needs.
    #[test]
    fn test_for_each_value_out_block_reports_tail() {
        let block = HirBlock::with_result(vec![], local(7), sp());
        let block_expr = wrap(HirExprKind::Block(Box::new(block)));
        let mut seen_tail = false;
        let handled = for_each_value_out(&block_expr, |sub| {
            if matches!(sub.kind, HirExprKind::Local(id) if id.0 == 7) {
                seen_tail = true;
            }
        });
        assert!(handled, "a Block is a control-flow form");
        assert!(
            seen_tail,
            "the Block's tail must be reported as a value-out"
        );
    }

    /// A statement-only `Block` (no tail result) reports nothing.
    #[test]
    fn test_for_each_value_out_block_without_tail_reports_nothing() {
        let block = HirBlock::new(vec![], sp());
        let block_expr = wrap(HirExprKind::Block(Box::new(block)));
        let mut n = 0;
        let handled = for_each_value_out(&block_expr, |_| n += 1);
        assert!(handled);
        assert_eq!(n, 0);
    }
}
