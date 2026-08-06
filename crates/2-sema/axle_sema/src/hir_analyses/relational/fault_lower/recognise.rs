//! The shape predicates behind the accessor stamp, and the indexes the retarget
//! reads it through.
//!
//! The predicates (`oob_guard_shape`, `non_fault_return`, `length_return`) are
//! pure — they answer what a body looks like and mutate nothing. They are
//! consumed once, by
//! [`crate::hir_analyses::relational::accessor_stamp`], which records the answer
//! on the function.
//!
//! What remains here are the two indexes the retarget needs — by function, and
//! by `(class, field)` — built from the stamped shape plus the type facts
//! already on the node (the index parameter's width, the element's scalarity).
//! Those are derived at the point of use rather than stamped: duplicating a fact
//! the node already carries is what reopens a drift channel.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    CmpOp, FunctionId, HirAccessor, HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt,
    HirStmtKind, HirType, TypeId,
};

/// A recognised *bounded read* accessor — faults `null` on an out-of-range
/// index, else returns `self.<data>[index]`.
#[derive(Clone)]
pub(super) struct BoundedRead {
    pub(super) class: TypeId,
    /// Parameter position of the index argument (call `args[param]`).
    pub(super) param: usize,
    /// The length field `F` the guard bounds against (`index >= self.<F>`).
    pub(super) bound_field: u32,
    /// The non-fault return expression (`self.<data>[index as i64]`), spliced in
    /// at the call site with the actuals substituted.
    pub(super) happy_path: HirExpr,
    /// The element type is an ownership-free scalar (the retarget gate).
    pub(super) elem_scalar: bool,
    /// Bit-width of the accessor's index parameter type (the `TP` in
    /// `index: TP`). The retarget substitutes `i as TP` for the index; the width
    /// gate (`index_bits >= len_bits`) proves that cast lossless, so the spliced
    /// `data[(i as TP) as i64]` reads the very slot the guard bounded.
    pub(super) index_bits: u32,
}

/// Index the program's stamped bounded-read accessors by function.
pub(super) fn bounded_reads(program: &HirProgram) -> HashMap<FunctionId, BoundedRead> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let Some(class) = f.kind.class() else {
            continue;
        };
        let Some(HirAccessor::BoundedRead {
            index_param,
            bound_field,
            happy_path,
        }) = &f.accessor
        else {
            continue;
        };
        let param = *index_param as usize;
        // A non-integer index parameter (no width) is never dischargeable —
        // reject rather than risk an unproven truncation.
        let Some(index_bits) = f.params.get(param).and_then(|p| int_bits(&p.ty)) else {
            continue;
        };
        out.insert(
            f.id,
            BoundedRead {
                class,
                param,
                bound_field: *bound_field,
                elem_scalar: is_scalar(&happy_path.ty),
                happy_path: (**happy_path).clone(),
                index_bits,
            },
        );
    }
    out
}

/// Bit-width of a signed integer type, `None` for anything else. Both the index
/// parameter and the length-accessor return must be sized integers for the
/// truncation-freeness width gate to mean anything.
pub(super) fn int_bits(ty: &HirType) -> Option<u32> {
    if matches!(ty, HirType::I8) {
        Some(8)
    } else if matches!(ty, HirType::I16) {
        Some(16)
    } else if matches!(ty, HirType::I32) {
        Some(32)
    } else if matches!(ty, HirType::I64) {
        Some(64)
    } else {
        None
    }
}

/// `(param, F)` when `guard` is `index < 0 || (index as i64) >= self.<F>` — the
/// canonical bounded-read fault. `index` is a parameter; `F` a self field.
pub(crate) fn oob_guard_shape(guard: &HirExpr) -> Option<(usize, u32)> {
    let HirExprKind::LogicBinary(b) = &guard.kind else {
        return None;
    };
    if !matches!(b.op, axle_hir::LogicOp::Or) {
        return None;
    }
    // `index >= self.<F>` on one side (the upper bound), `index < 0` on the other.
    let (p1, f) = upper_bound(&b.lhs).or_else(|| upper_bound(&b.rhs))?;
    let p2 = lower_zero(&b.lhs).or_else(|| lower_zero(&b.rhs))?;
    (p1 == p2).then_some((p1, f))
}

/// `(param, F)` for `(param [as i64]) >= self.<F>`.
fn upper_bound(e: &HirExpr) -> Option<(usize, u32)> {
    let HirExprKind::CmpBinary(b) = &e.kind else {
        return None;
    };
    if !matches!(b.op, CmpOp::GreaterEq) {
        return None;
    }
    let p = param_pos(peel_cast(&b.lhs))?;
    let f = self_field(&b.rhs)?;
    Some((p, f))
}

/// The parameter position for `param < 0`.
fn lower_zero(e: &HirExpr) -> Option<usize> {
    let HirExprKind::CmpBinary(b) = &e.kind else {
        return None;
    };
    if !matches!(b.op, CmpOp::Less) {
        return None;
    }
    let p = param_pos(peel_cast(&b.lhs))?;
    matches!(&b.rhs.kind, HirExprKind::IntLiteral(0)).then_some(p)
}

/// A recognised *length accessor* — `return self.<F>` — with the id needed to
/// resolve a guard's `recv.len()` call and the bit-width of its return type
/// (`len_bits`, the `TS` in the truncation-freeness width gate).
#[derive(Clone, Copy)]
pub(super) struct LenAccessor {
    pub(super) fid: FunctionId,
    pub(super) len_bits: u32,
}

/// A class → the fields some `return self.<F>` length accessor exposes, keyed
/// `(class, F) -> LenAccessor`.
pub(super) fn length_accessor_fields(program: &HirProgram) -> HashMap<(TypeId, u32), LenAccessor> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let Some(class) = f.kind.class() else {
            continue;
        };
        let Some(HirAccessor::Length { field }) = &f.accessor else {
            continue;
        };
        // A non-integer length return can never bound an index — skip it.
        let Some(len_bits) = int_bits(&f.return_type) else {
            continue;
        };
        out.insert(
            (class, *field),
            LenAccessor {
                fid: f.id,
                len_bits,
            },
        );
    }
    out
}

/// The field `F` when `body` is a single `return self.<F> [as T]`.
pub(crate) fn length_return(body: &HirBlock) -> Option<u32> {
    let ret = sole_return(body)?;
    self_field(peel_cast(ret))
}

/// The single trailing `return` value of `body`.
fn sole_return(body: &HirBlock) -> Option<&HirExpr> {
    if let Some(r) = &body.result {
        return Some(r);
    }
    body.stmts.iter().find_map(|s| {
        if let HirStmtKind::Return(Some(e)) = &s.kind {
            Some(e)
        } else {
            None
        }
    })
}

/// The non-fault return value of a bounded read — the single, **unconditional**
/// trailing `return <expr>` (or block result) after the leading fault-guard `if`,
/// referencing only `self` / parameters. Rejects any branchy tail (several
/// returns, or a `return` nested inside an `if` / loop) and any tail that binds a
/// local the spliced expression reads.
///
/// The strictness is soundness, not taste: the earlier walk returned the *first*
/// `return` found anywhere in the tail — so a conditional `if (i == 0) { return
/// self.header; }` before the real trailing `return self.data[i]` was spliced
/// **unconditionally**, silently returning the wrong element; and a tail-local in
/// the spliced expression would dangle at the call site (no binding to resolve).
pub(crate) fn non_fault_return(body: &HirBlock) -> Option<HirExpr> {
    // Everything after the guard (`stmts[0]`) is the happy path.
    let tail = body.stmts.get(1..)?;
    let happy = tail_return(tail, body.result.as_deref())?;
    // A free `Local` in the spliced expression would dangle at the call site.
    (!mentions_local(&happy)).then_some(happy)
}

/// The single unconditional return of a straight-line tail: exactly one trailing
/// `return <e>` (optionally wrapped in one plain / `unsafe` block, which lowers to
/// a `Block`), or the block result when the tail carries no statement. `None` for
/// any branchy or multi-statement tail.
fn tail_return(tail: &[HirStmt], result: Option<&HirExpr>) -> Option<HirExpr> {
    match tail {
        [] => result.cloned(),
        [only] => match &only.kind {
            HirStmtKind::Return(Some(e)) => Some(e.clone()),
            HirStmtKind::Block(b) => tail_return(&b.stmts, b.result.as_deref()),
            _ => None,
        },
        _ => None,
    }
}

/// `true` when `e`'s subtree reads a `Local` — a binding local to the accessor
/// body, which has no meaning once the expression is spliced at a call site.
pub(super) fn mentions_local(e: &HirExpr) -> bool {
    struct W(bool);
    impl HirVisit for W {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(&e.kind, HirExprKind::Local(_)) {
                self.0 = true;
            }
            if !self.0 {
                walk_hir_expr(self, e);
            }
        }
    }
    let mut w = W(false);
    w.visit_expr(e);
    w.0
}

fn param_pos(e: &HirExpr) -> Option<usize> {
    if let HirExprKind::Param(p) = &e.kind {
        Some(p.0 as usize)
    } else {
        None
    }
}

pub(super) fn self_field(e: &HirExpr) -> Option<u32> {
    if let HirExprKind::Field(fa) = &e.kind {
        is_self(&fa.receiver).then_some(fa.index)
    } else {
        None
    }
}

fn is_self(e: &HirExpr) -> bool {
    matches!(&e.kind, HirExprKind::SelfExpr) || matches!(&e.kind, HirExprKind::Param(p) if p.0 == 0)
}

pub(super) fn peel_cast(e: &HirExpr) -> &HirExpr {
    if let HirExprKind::Cast(c) = &e.kind {
        peel_cast(&c.expr)
    } else {
        e
    }
}

pub(super) fn is_scalar(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirIfStmt, HirNodeId, HirStmt, LocalId};

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }
    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), Span::dummy())
    }
    /// A stand-in for the leading fault-guard `stmts[0]`, which `non_fault_return`
    /// skips unconditionally.
    fn guard_placeholder() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(node(HirExprKind::IntLiteral(0))),
            Span::dummy(),
        )
    }

    /// A branchy tail — `if (cond) { return A } return B` — must be rejected. The
    /// earlier walk spliced the FIRST return found (`A`, the *conditional* one),
    /// silently returning the wrong element for every index. Reddens without the
    /// strict single-unconditional-tail rule.
    #[test]
    fn test_non_fault_return_rejects_a_conditional_early_return() {
        let inner = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: node(HirExprKind::BoolLiteral(true)),
                then_block: HirBlock::new(
                    vec![ret(node(HirExprKind::IntLiteral(1)))],
                    Span::dummy(),
                ),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(
            vec![
                guard_placeholder(),
                inner,
                ret(node(HirExprKind::IntLiteral(2))),
            ],
            Span::dummy(),
        );
        assert!(
            non_fault_return(&body).is_none(),
            "a bounded read with a conditional early return is not a single \
             unconditional trailing return — it must not be recognised"
        );
    }

    /// A single trailing return that reads a **local** bound in the accessor body
    /// must be rejected: splicing it at a call site would reference a binding that
    /// does not exist there (a dangling local).
    #[test]
    fn test_non_fault_return_rejects_a_tail_local() {
        let body = HirBlock::new(
            vec![
                guard_placeholder(),
                ret(node(HirExprKind::Local(LocalId::new(5)))),
            ],
            Span::dummy(),
        );
        assert!(
            non_fault_return(&body).is_none(),
            "a happy path reading a tail-local would dangle when spliced"
        );
    }

    /// The straight-line accessor shape — a single unconditional `return <expr>`
    /// referencing only a parameter (no local) — IS recognised (the happy sample
    /// stays green; the strict rule rejects only branchy / local-reading tails).
    #[test]
    fn test_non_fault_return_accepts_a_single_param_return() {
        let happy = node(HirExprKind::Param(axle_hir::ParamId::new(1)));
        let body = HirBlock::new(vec![guard_placeholder(), ret(happy)], Span::dummy());
        assert!(
            non_fault_return(&body).is_some(),
            "a single unconditional return referencing no local is the recognised happy path"
        );
    }
}
