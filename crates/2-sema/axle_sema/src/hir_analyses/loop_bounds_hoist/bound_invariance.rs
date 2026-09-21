//! Is a loop bound safe to evaluate **once**, at the preheader?
//!
//! The hoist replaces a per-iteration `arr[i]` guard with a single
//! `n <= arr.length` precheck. `n` is still re-evaluated every iteration, so
//! the substitution only holds if `n` cannot move after the precheck. This
//! module is that proof, and it is one-sided: it names the shapes that
//! disqualify a bound and admits everything else, so every shape must be
//! classified explicitly.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind};

use super::keys::{is_mutated, place_key, ArrayKey};

/// Whether the loop bound is safe to precheck once at entry: it references no
/// place the body reassigns, reads no memory whose per-iteration mutation the
/// `mutated` set cannot model (an array element, a pointee, or a field whose
/// base `place_key` cannot key), writes nothing itself, and hands control to
/// nothing that could. A bound that can grow past the length the precheck
/// asserted is a silent out-of-bounds once the per-iteration guard is dropped;
/// the safe direction is to keep the guard.
pub(super) fn bound_is_invariant(bound: &HirExpr, mutated: &HashSet<ArrayKey>) -> bool {
    let mut w = BoundInvariance {
        mutated,
        invariant: true,
    };
    w.visit_expr(bound);
    w.invariant
}

/// Sets `invariant = false` on the first node [`disqualifies`] rejects, or on
/// the first reference to a body-mutated place.
struct BoundInvariance<'a> {
    mutated: &'a HashSet<ArrayKey>,
    invariant: bool,
}

/// Whether this node alone makes the bound unsafe to evaluate once — it reads
/// memory whose per-iteration mutation the `mutated` set cannot model, writes
/// memory itself, or hands control to code that can do either.
///
/// Enumerated (not `_`) because the default runs the *unsafe* way: an
/// unclassified kind reads as invariant, the bound is prechecked once, and a
/// bound that then grows past the checked length indexes out of bounds with the
/// per-iteration guard already dropped. A new `HirExprKind` must break this
/// match rather than inherit "cannot move".
fn disqualifies(expr: &HirExpr) -> bool {
    match &expr.kind {
        // Writes nothing, so it cannot move a bound out from under a hoist.
        HirExprKind::Prefetch(_) => false,
        // An array element (`sizes[0]`) or a pointee (`*p`): the store that
        // changes them leaves the *binding* untouched, so it never enters
        // `mutated` yet does change the value read here.
        HirExprKind::Index(_) | HirExprKind::Deref(_) => true,
        // A field whose base `place_key` cannot key (a shared/weak or
        // computed-base field, `self.a.b`, `obj?.f`) — the write to it is
        // exactly what `super::keys::field_base` likewise refuses to record.
        HirExprKind::Field(_) | HirExprKind::SafeField(_) => place_key(expr).is_none(),
        // Control handed to code that can store anywhere, or that releases a
        // buffer / runs a user destructor on the way (`ShareOwned` frees the
        // original `own` buffer, a `RefcountDec` at zero runs `drop()`).
        HirExprKind::Call(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::TaskIsAlive(_)
        | HirExprKind::FutureIsDone(_)
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::WeakDec(_) => true,
        // The bound is re-evaluated every iteration, so a write inside it
        // (`while (i < n++)`) moves it every time — and the `mutated` set is
        // built from the loop *body* alone, so it never sees this write.
        // `&n` opens the same channel through a pointer.
        HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::AddrOf(_) => true,
        // Reads of the `Local` / `Param` / keyable-field places the `mutated`
        // check covers, plus literals, operators and value construction — none
        // can change between two evaluations on its own.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => false,
    }
}

impl HirVisit for BoundInvariance<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let touches_mutated = place_key(expr).is_some_and(|key| is_mutated(&key, self.mutated));
        if touches_mutated || disqualifies(expr) {
            self.invariant = false;
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{AccessBytes, HirLValue, HirLenSource, HirNodeId, HirType, IncDecOp, LocalId};

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn test_bound_is_invariant_mutated_local_is_variant() {
        let mut mutated = HashSet::new();
        mutated.insert(ArrayKey::Local(2));
        assert!(!bound_is_invariant(&local(2), &mutated));
    }

    #[test]
    fn test_bound_is_invariant_untouched_local_is_invariant() {
        assert!(bound_is_invariant(&local(2), &HashSet::new()));
    }

    #[test]
    fn test_bound_is_invariant_literal_is_invariant() {
        assert!(bound_is_invariant(&int(16), &HashSet::new()));
    }

    /// A bound that reads an array element (`while i < sizes[0]`) is NOT
    /// invariant: an element store `sizes[0] = sizes[0] + 1` never enters the
    /// `mutated` set (it reassigns no binding), yet grows the bound each
    /// iteration. Trusting it would elide `arr[i]`'s guard while `i` climbs
    /// past the prechecked length — an out-of-bounds write.
    #[test]
    fn test_bound_is_invariant_array_element_read_is_variant() {
        let indexed = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(local(2)),
                idx: Box::new(int(0)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        );
        // Empty `mutated`: the element store is invisible to it, which is
        // exactly why the read itself must disqualify the bound.
        assert!(!bound_is_invariant(&indexed, &HashSet::new()));
    }

    /// A bound that dereferences a pointer (`while i < *p`) is NOT invariant:
    /// a `*p = …` store is not recorded in `mutated`, so the pointee can grow
    /// unseen — same out-of-bounds hazard as the array-element bound.
    #[test]
    fn test_bound_is_invariant_pointee_read_is_variant() {
        let deref = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Deref(Box::new(local(2))),
        );
        assert!(!bound_is_invariant(&deref, &HashSet::new()));
    }

    /// `while (i < n++)` moves its own bound every iteration. The write sits in
    /// the *condition*, so the body scan's `mutated` set never records it — the
    /// bound expression itself must refuse.
    #[test]
    fn test_bound_is_invariant_self_incrementing_bound_is_variant() {
        let inc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IncDec(axle_hir::HirIncDecExpr {
                target: HirLValue::Local(LocalId::new(2)),
                op: IncDecOp::PostInc,
            }),
        );
        assert!(!bound_is_invariant(&inc, &HashSet::new()));
    }

    /// The assignment form of the same hazard: `while (i < (n = n + 1))`.
    #[test]
    fn test_bound_is_invariant_assigning_bound_is_variant() {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(int(1)),
            }),
        );
        assert!(!bound_is_invariant(&assign, &HashSet::new()));
    }
}
