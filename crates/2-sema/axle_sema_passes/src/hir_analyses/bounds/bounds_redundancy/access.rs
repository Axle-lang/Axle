//! What a tracked index access *is*, and the two recognisers that decide
//! whether one HIR index expression qualifies.
//!
//! Separated from the walk ([`super::scan`]) so the graph-shape description and
//! the "does this shape qualify" question are read apart: everything here is a
//! pure function of one expression plus the function's binding-stability facts,
//! and nothing here knows what a CFG node is.
//!
//! Every `_ =>` arm here is a shape recogniser answering "not this form"; none
//! dispatches over all expression kinds, so none can hide a new one.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ops::ArithOp;

use axle_hir::expr::{HirExpr, HirExprKind};

/// The array base of a tracked index access — a bare, never-rebound binding
/// (its stability is checked at record time). Two accesses share a base only
/// when codegen addresses the same array object, so the guard length is the
/// same at both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    /// A `let` binding never reassigned or address-taken in the function.
    Local(u32),
    /// A parameter never reassigned or address-taken in the function.
    Param(u32),
}

/// A recorded index access: the pieces [`super::covers`] needs to decide
/// whether one access's guard covers another's.
#[derive(Debug, Clone, Copy)]
pub(super) struct Access {
    /// The array base binding.
    pub(super) base: Base,
    /// The induction / index variable of the affine index `var + off`, or
    /// `None` for a purely constant index.
    pub(super) var: Option<LocalId>,
    /// The constant offset of the affine index `var + off`.
    pub(super) off: i128,
    /// Whether this access still carries a runtime guard (a covered access is
    /// only ever flipped from `Checked`).
    pub(super) checked: bool,
    /// The CFG node (basic block) this access lives in — the id the builder
    /// minted for the node this access was described as part of.
    pub(super) node: usize,
    /// The receiver expression's HIR node id — where a journal verdict about
    /// this access is anchored, since the CFG node above is the pass's own
    /// numbering and no query reaches it.
    pub(super) node_id: HirNodeId,
}

/// Reduce an index receiver to a stable array base, or `None` when it is not
/// a bare binding or the binding is reassigned / address-taken somewhere in
/// the function (so its array object — and length — cannot be assumed
/// identical between two accesses).
pub(super) fn base_of(e: &HirExpr, wl: &HashSet<LocalId>, wp: &HashSet<ParamId>) -> Option<Base> {
    match &e.kind {
        HirExprKind::Local(id) if !wl.contains(id) => Some(Base::Local(id.0)),
        HirExprKind::Param(id) if !wp.contains(id) => Some(Base::Param(id.0)),
        _ => None,
    }
}

/// Reduce an index expression to affine form `var + off`, or `None` when it
/// is not a supported shape. Supported: a literal, a bare local, and
/// `local ± literal`.
///
/// The variable must be stable across the function (`wl` is the set of locals
/// the body reassigns or takes the address of): the coverage rule compares two
/// accesses' offsets against a *shared* `v`, so a `v` that can change between
/// them makes `kD >= kA` say nothing. `a[v + 2]; v = 100000; a[v];` is the
/// shape it rejects — see the module doc's rule 6 for why this is checked here
/// rather than left to the non-negative witness.
pub(super) fn affine_of(e: &HirExpr, wl: &HashSet<LocalId>) -> Option<(Option<LocalId>, i128)> {
    let (var, off) = match &e.kind {
        HirExprKind::IntLiteral(n) => (None, *n),
        HirExprKind::Local(v) => (Some(*v), 0),
        HirExprKind::ArithBinary(b) => match b.op {
            ArithOp::Add => add_affine(&b.lhs, &b.rhs)?,
            // `local - literal`; a `- INT_MIN` offset overflows and is
            // dropped (conservative).
            ArithOp::Sub => match (as_local(&b.lhs), b.rhs.as_int_literal()) {
                (Some(v), Some(n)) => (Some(v), n.checked_neg()?),
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    };
    if var.is_some_and(|v| wl.contains(&v)) {
        return None;
    }
    Some((var, off))
}

/// `local + literal` or `literal + local` → `(Some(local), literal)`.
fn add_affine(lhs: &HirExpr, rhs: &HirExpr) -> Option<(Option<LocalId>, i128)> {
    if let (Some(v), Some(n)) = (as_local(lhs), rhs.as_int_literal()) {
        return Some((Some(v), n));
    }
    if let (Some(n), Some(v)) = (lhs.as_int_literal(), as_local(rhs)) {
        return Some((Some(v), n));
    }
    None
}

/// `Some(id)` when `e` is a bare local read.
fn as_local(e: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Local(id) = &e.kind {
        Some(*id)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirArithBinary;

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(n: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    /// `local + literal`.
    fn plus(v: u32, n: i128) -> HirExpr {
        expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(local(v)),
            rhs: Box::new(lit(n)),
            unified_ty: HirType::I64,
            signedness: Default::default(),
            exactness: Default::default(),
        }))
    }

    #[test]
    fn test_affine_of_reads_a_stable_local_and_offset() {
        let stable = HashSet::new();
        assert_eq!(
            affine_of(&plus(3, 2), &stable),
            Some((Some(LocalId::new(3)), 2))
        );
        assert_eq!(
            affine_of(&local(3), &stable),
            Some((Some(LocalId::new(3)), 0))
        );
        assert_eq!(affine_of(&lit(7), &stable), Some((None, 7)));
    }

    /// The coverage rule compares two offsets against a *shared* `v`, so a `v`
    /// the body can reassign between the two accesses makes `kD >= kA` prove
    /// nothing. Rejecting it at the affine step is what rule 6 states.
    #[test]
    fn test_affine_of_rejects_a_reassigned_index_variable() {
        let written: HashSet<LocalId> = [LocalId::new(3)].into_iter().collect();
        assert_eq!(affine_of(&plus(3, 2), &written), None);
        assert_eq!(affine_of(&local(3), &written), None);
        // A constant index has no variable to destabilise.
        assert_eq!(affine_of(&lit(7), &written), Some((None, 7)));
    }

    /// A receiver the body rebinds is not a stable base: the array object it
    /// names at the second access need not be the one the first guard checked.
    #[test]
    fn test_base_of_rejects_a_rebound_binding() {
        let wp = HashSet::new();
        let stable = HashSet::new();
        assert_eq!(base_of(&local(4), &stable, &wp), Some(Base::Local(4)));
        let written: HashSet<LocalId> = [LocalId::new(4)].into_iter().collect();
        assert_eq!(base_of(&local(4), &written, &wp), None);
        // Not a bare binding at all.
        assert_eq!(base_of(&lit(1), &stable, &wp), None);
    }
}
