//! Condition decomposition — thread a boolean condition through its truth
//! tables (`&&` / `||` / `!`) and fold a comparison into the keyed
//! `(DiffKey, MaxBound)` edges it proves under a given truth value.

use axle_hir_core::ids::ParamId;
use axle_hir_core::ops::{CmpOp, LogicOp, UnaryOp};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::relational::{DiffKey, MaxBound};

use super::operands::operand_affine;
use crate::hir_analyses::relational::domain::terms::{KeyMap, Rel, Term};

/// Which way a guard condition evaluated on the edge being described: the
/// then-arm sees `Holds`, the else-arm `Fails`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GuardOutcome {
    Holds,
    Fails,
}

impl GuardOutcome {
    /// The outcome of the negated condition.
    pub(crate) fn negated(self) -> Self {
        match self {
            Self::Holds => Self::Fails,
            Self::Fails => Self::Holds,
        }
    }
}

/// Decompose a boolean condition, assumed to hold with truth value `truth`,
/// into the difference constraints it proves. Handles the comparison operators
/// directly and threads `&&` / `||` / `!` by their truth tables. A shape it
/// cannot turn into a `≤` bound (`==` on the false edge, an operand that is not
/// a term) contributes nothing — never an unsound relation.
pub(crate) fn decompose(
    cond: &HirExpr,
    truth: GuardOutcome,
    out: &mut Vec<Rel>,
    recv: Option<ParamId>,
) {
    match &cond.kind {
        HirExprKind::CmpBinary(b) => {
            let (Some(a), Some(c)) = (operand_affine(&b.lhs, recv), operand_affine(&b.rhs, recv))
            else {
                return;
            };
            cmp_facts(b.op, a, c, truth, out);
        }
        HirExprKind::LogicBinary(b) => match (b.op, truth) {
            // `x && y` is true ⟹ both hold; false ⟹ nothing (either may fail).
            (LogicOp::And, GuardOutcome::Holds) => {
                decompose(&b.lhs, GuardOutcome::Holds, out, recv);
                decompose(&b.rhs, GuardOutcome::Holds, out, recv);
            }
            // `x || y` is false ⟹ both fail; true ⟹ nothing.
            (LogicOp::Or, GuardOutcome::Fails) => {
                decompose(&b.lhs, GuardOutcome::Fails, out, recv);
                decompose(&b.rhs, GuardOutcome::Fails, out, recv);
            }
            _ => {}
        },
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::LogicalNot) => {
            decompose(&u.operand, truth.negated(), out, recv);
        }
        _ => {}
    }
}

/// The difference constraints a comparison `(a + oa) OP (c + oc)` proves under
/// `truth`. The constant offsets fold into the bound: `a + oa < c + oc` is
/// `a − c ≤ (oc − oa) − 1`; a non-strict `≤` drops the `− 1`; the reversed
/// operand order mirrors it. `==` proves both directions only when true, `!=`
/// only when false.
fn cmp_facts(
    op: CmpOp,
    (a, oa): (Term, i128),
    (c, oc): (Term, i128),
    truth: GuardOutcome,
    out: &mut Vec<Rel>,
) {
    // `a < c`  ⟹  a − c ≤ (oc − oa) − 1 ;  `a ≤ c`  ⟹  a − c ≤ oc − oa.
    let lt_ac = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: a,
            lo: c,
            c: (oc - oa) - 1,
        })
    };
    let le_ac = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: a,
            lo: c,
            c: oc - oa,
        })
    };
    let lt_ca = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: c,
            lo: a,
            c: (oa - oc) - 1,
        })
    };
    let le_ca = |out: &mut Vec<Rel>| {
        out.push(Rel {
            hi: c,
            lo: a,
            c: oa - oc,
        })
    };
    match (op, truth) {
        (CmpOp::Less, GuardOutcome::Holds) | (CmpOp::GreaterEq, GuardOutcome::Fails) => lt_ac(out), // a < c
        (CmpOp::Less, GuardOutcome::Fails) | (CmpOp::GreaterEq, GuardOutcome::Holds) => le_ca(out), // a >= c  (c <= a)
        (CmpOp::LessEq, GuardOutcome::Holds) | (CmpOp::Greater, GuardOutcome::Fails) => le_ac(out), // a <= c
        (CmpOp::LessEq, GuardOutcome::Fails) | (CmpOp::Greater, GuardOutcome::Holds) => lt_ca(out), // a > c   (c < a)
        (CmpOp::Eq, GuardOutcome::Holds) | (CmpOp::NotEq, GuardOutcome::Fails) => {
            le_ac(out);
            le_ca(out);
        }
        (CmpOp::Eq, GuardOutcome::Fails) | (CmpOp::NotEq, GuardOutcome::Holds) => {}
    }
}

/// Resolve a [`Rel`] over terms into a keyed `(DiffKey, MaxBound)` edge,
/// minting keys as needed. `None` when either term is past the key cap.
pub(crate) fn to_edge(keys: &mut KeyMap, r: Rel) -> Option<(DiffKey, MaxBound)> {
    let hi = keys.intern(r.hi)?;
    let lo = keys.intern(r.lo)?;
    Some((DiffKey::new(hi, lo), MaxBound { limit: r.c }))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::HirCmpBinary;

    use super::*;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(k: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(k))
    }

    fn sub(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: Default::default(),
            op: ArithOp::Sub,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }))
    }

    fn cmp(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::CmpBinary(HirCmpBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
        }))
    }

    #[test]
    fn test_decompose_lt_literal_bounds_against_zero() {
        // `i < 5` true ⟹ i − 0 ≤ 4 (against κ0).
        let c = cmp(CmpOp::Less, local(1), lit(5));
        let mut out = Vec::new();
        decompose(&c, GuardOutcome::Holds, &mut out, None);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].hi, out[0].lo, out[0].c),
            (Term::Local(LocalId::new(1)), Term::Zero, 4)
        );
    }

    #[test]
    fn test_decompose_ge_literal_one_is_lower_bound_one() {
        // `i >= 1` true ⟹ 0 − i ≤ −1 (i.e. i ≥ 1), the a[i-1] lower witness.
        let c = cmp(CmpOp::GreaterEq, local(1), lit(1));
        let mut out = Vec::new();
        decompose(&c, GuardOutcome::Holds, &mut out, None);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].hi, out[0].lo, out[0].c),
            (Term::Zero, Term::Local(LocalId::new(1)), -1)
        );
    }

    #[test]
    fn test_decompose_lt_term_minus_literal_folds_offset() {
        // `i < n - 1` true ⟹ i − n ≤ −2.
        let c = cmp(CmpOp::Less, local(1), sub(local(2), lit(1)));
        let mut out = Vec::new();
        decompose(&c, GuardOutcome::Holds, &mut out, None);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].hi, out[0].lo, out[0].c),
            (
                Term::Local(LocalId::new(1)),
                Term::Local(LocalId::new(2)),
                -2
            )
        );
    }

    #[test]
    fn test_decompose_less_true_gives_strict_lt_edge() {
        // `i < n` true ⟹ i − n ≤ −1.
        let c = cmp(CmpOp::Less, local(1), local(2));
        let mut out = Vec::new();
        decompose(&c, GuardOutcome::Holds, &mut out, None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].hi, Term::Local(LocalId::new(1)));
        assert_eq!(out[0].lo, Term::Local(LocalId::new(2)));
        assert_eq!(out[0].c, -1);
    }

    #[test]
    fn test_decompose_ge_false_gives_strict_lt_edge() {
        // `size >= cap` false ⟹ size < cap ⟹ size − cap ≤ −1 (the staircase
        // fall-through edge).
        let c = cmp(CmpOp::GreaterEq, local(3), local(4));
        let mut out = Vec::new();
        decompose(&c, GuardOutcome::Fails, &mut out, None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].hi, Term::Local(LocalId::new(3)));
        assert_eq!(out[0].lo, Term::Local(LocalId::new(4)));
        assert_eq!(out[0].c, -1);
    }

    #[test]
    fn test_decompose_eq_false_yields_nothing() {
        // `!=`/`==` on the non-proving edge must add no relation.
        let c = cmp(CmpOp::Eq, local(1), local(2));
        let mut out = Vec::new();
        decompose(&c, GuardOutcome::Fails, &mut out, None);
        assert!(out.is_empty(), "== on the false edge proves no difference");
    }

    #[test]
    fn test_decompose_and_true_threads_both_sides() {
        // `i >= 0 && i < n` true ⟹ both edges.
        let left = cmp(CmpOp::GreaterEq, local(1), node(HirExprKind::IntLiteral(0)));
        let right = cmp(CmpOp::Less, local(1), local(2));
        let and = node(HirExprKind::LogicBinary(axle_hir::expr::HirLogicBinary {
            op: LogicOp::And,
            lhs: Box::new(left),
            rhs: Box::new(right),
        }));
        let mut out = Vec::new();
        decompose(&and, GuardOutcome::Holds, &mut out, None);
        assert_eq!(out.len(), 2, "both conjuncts contribute a relation");
    }
}
