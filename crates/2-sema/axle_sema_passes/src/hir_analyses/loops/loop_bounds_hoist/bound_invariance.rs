//! Is a loop bound safe to evaluate **once**, at the preheader?
//!
//! The hoist replaces a per-iteration `arr[i]` guard with a single `n <=
//! arr.length` precheck. `n` is still re-evaluated every iteration, so the
//! substitution only holds if `n` cannot move after the precheck.
//!
//! This module is that proof, and it is one-sided: it names the shapes that
//! disqualify a bound and admits everything else, so every shape must be
//! classified explicitly.

use axle_hir::expr::{HirExpr, NodeEffect};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::keys::{is_mutated, place_key};
use super::writes::Mutated;

/// Whether the loop bound is safe to precheck once at entry: it references no
/// place the body reassigns, reads no memory whose per-iteration mutation the
/// `mutated` set cannot model (an array element, a pointee, or a field whose
/// base `place_key` cannot key), writes nothing itself, and hands control to
/// nothing that could.
///
/// A bound that can grow past the length the precheck asserted is a silent
/// out-of-bounds once the per-iteration guard is dropped; the safe direction is
/// to keep the guard.
pub(super) fn bound_is_invariant(bound: &HirExpr, mutated: &Mutated) -> bool {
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
    mutated: &'a Mutated<'a>,
    invariant: bool,
}

/// Whether this node alone makes the bound unsafe to evaluate once — it reads
/// memory whose per-iteration mutation the `mutated` set cannot model, writes
/// memory itself, or hands control to code that can do either.
///
/// Matched exhaustively over [`NodeEffect`], whose own match over the kinds has
/// no wildcard: the default runs the *unsafe* way (an unclassified kind reads
/// as invariant and the per-iteration guard is dropped over a bound that moves).
fn disqualifies(expr: &HirExpr) -> bool {
    match expr.kind.effect() {
        // An array element (`sizes[0]`) or a pointee (`*p`): the store that
        // changes them leaves the *binding* untouched, so it never enters
        // `mutated` yet does change the value read here.
        NodeEffect::ReadIndirect => true,

        // A field whose chain `place_key` cannot key (a shared/weak receiver
        // anywhere in it, or an optional one, `obj?.f`) — the write to it is
        // exactly what `super::keys::field_base` likewise refuses to record.
        NodeEffect::ReadField => place_key(expr).is_none(),

        // Control handed to code that can store anywhere — a constructor
        // included — or that releases a buffer and can run a destructor.
        NodeEffect::Call(_)
        | NodeEffect::Construct
        | NodeEffect::Release
        | NodeEffect::TaskRuntime => true,

        // The bound is re-evaluated every iteration, so a write inside it
        // (`while (i < n++)`) moves it every time — and the `mutated` set is
        // built from the loop *body* alone, so it never sees this write.
        // `&n` opens the same channel through a pointer.
        NodeEffect::Write | NodeEffect::AddressOf(_) => true,
        NodeEffect::Pure => false,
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
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::{ArithOp, IncDecOp};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, CtorDisposition, HirLenSource};

    use axle_hir::expr::{HirAllocation, HirArithBinary, HirExprKind, HirLValue};

    use super::*;
    use crate::hir_analyses::loop_bounds_hoist::keys::ArrayKey;
    use crate::hir_analyses::loop_bounds_hoist::writes::ClassFamilies;

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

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
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Local(LocalId::new(2)));
        assert!(!bound_is_invariant(&local(2), &mutated));
    }

    #[test]
    fn test_bound_is_invariant_untouched_local_is_invariant() {
        assert!(bound_is_invariant(
            &local(2),
            &Mutated::new(&ClassFamilies::default())
        ));
    }

    #[test]
    fn test_bound_is_invariant_literal_is_invariant() {
        assert!(bound_is_invariant(
            &int(16),
            &Mutated::new(&ClassFamilies::default())
        ));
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
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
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
        assert!(!bound_is_invariant(
            &indexed,
            &Mutated::new(&ClassFamilies::default())
        ));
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
        assert!(!bound_is_invariant(
            &deref,
            &Mutated::new(&ClassFamilies::default())
        ));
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
            HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(2)),
                op: IncDecOp::PostInc,
            }),
        );
        assert!(!bound_is_invariant(
            &inc,
            &Mutated::new(&ClassFamilies::default())
        ));
    }

    /// The assignment form of the same hazard: `while (i < (n = n + 1))`.
    #[test]
    fn test_bound_is_invariant_assigning_bound_is_variant() {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(int(1)),
            }),
        );
        assert!(!bound_is_invariant(
            &assign,
            &Mutated::new(&ClassFamilies::default())
        ));
    }

    fn construct(ctor: CtorDisposition) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::StackAlloc(HirAllocation {
                ty: TypeId::new(1),
                args: vec![local(2)],
                strategy: Default::default(),
                ctor,
                escape: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            }),
        )
    }

    /// `while (i < c.len + new Bumper(c).zero)`: a constructor is a call, and
    /// one that writes `c.len` moves the bound with no store in the body for
    /// `mutated` to record.
    #[test]
    fn test_bound_is_invariant_constructor_call_is_variant() {
        assert!(!bound_is_invariant(
            &construct(CtorDisposition::Invoked),
            &Mutated::new(&ClassFamilies::default())
        ));
    }

    /// With no constructor to call, building the value moves nothing.
    #[test]
    fn test_bound_is_invariant_allocation_without_constructor_is_invariant() {
        assert!(bound_is_invariant(
            &construct(CtorDisposition::NoConstructor),
            &Mutated::new(&ClassFamilies::default())
        ));
    }

    /// `i < n + (n = 1)`: the write is an operand of arithmetic, and a walk that
    /// stopped at the arithmetic node would never reach it.
    #[test]
    fn test_bound_is_invariant_write_nested_under_arithmetic_is_variant() {
        let write = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(int(1)),
            }),
        );
        let bound = add(local(3), write);
        assert!(!bound_is_invariant(
            &bound,
            &Mutated::new(&ClassFamilies::default())
        ));
    }

    #[test]
    fn test_bound_is_invariant_arithmetic_over_untouched_locals_is_invariant() {
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Local(LocalId::new(2)));
        assert!(bound_is_invariant(&add(local(3), int(1)), &mutated));
    }

    /// A parameter rebound in the body moves the bound it is read into.
    #[test]
    fn test_bound_is_invariant_read_of_a_rebound_param_is_variant() {
        let param = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(1)),
        );
        let families = ClassFamilies::default();
        let mut mutated = Mutated::new(&families);
        mutated.record(ArrayKey::Param(ParamId::new(1)));
        assert!(!bound_is_invariant(&param, &mutated));
    }

    /// `&n` opens a pointer through which the bound can be stored, and the body's
    /// writes do not show that store.
    #[test]
    fn test_bound_is_invariant_address_taken_bound_is_variant() {
        let address = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::AddrOf(Box::new(local(2))),
        );
        assert!(!bound_is_invariant(
            &address,
            &Mutated::new(&ClassFamilies::default())
        ));
    }
}
