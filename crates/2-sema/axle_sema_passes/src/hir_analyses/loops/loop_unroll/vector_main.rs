//! Recognise the vector main loop `hir_passes::loops::auto_vectorize` emits.
//!
//! The rewrite has two output shapes, and both are a body of exactly one
//! statement:
//!
//! * **element-wise** — a [`VectorOp::Store`] writing the vectorised right-hand
//!   side. Nothing else in the language lowers to that: a source-level SIMD
//!   store is an expression inside a larger body, so a C-style `for` whose whole
//!   body is one vector store is the rewrite's own output.
//! * **reduction** — an assignment folding a vector-typed accumulator,
//!   `vacc = vacc + <vector addend>`. The vector type on the target is what
//!   makes it unmistakable: a source-level loop cannot name a `Vec` local, since
//!   the type has no surface spelling outside the SIMD builtins.
//!
//! Both need the same thing from the caller, and the reduction needs it more:
//! its serial chain runs through the accumulator itself, so without several
//! iterations in flight the loop is one dependent add per vector.

use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorOp;

use axle_hir::expr::{HirCallTarget, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmtKind};

/// `true` when `body` is one of the two single-statement bodies
/// `auto_vectorize` emits as its main loop.
pub(super) fn is_vector_main_body(body: &HirBlock) -> bool {
    if body.result.is_some() {
        return false;
    }
    let [stmt] = body.stmts.as_slice() else {
        return false;
    };
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return false;
    };
    match &e.kind {
        HirExprKind::Call(call) => matches!(
            call.target,
            HirCallTarget::VectorBuiltin {
                op: VectorOp::Store,
                ..
            }
        ),
        // The reduction fold. Keyed on the assignment being *to a vector-typed
        // local*, not on the shape of what it assigns, so a future addend form
        // (a different reduce op, a widened lane) is recognised unchanged.
        HirExprKind::Assign(a) => {
            matches!(a.target, HirLValue::Local(_)) && matches!(a.value.ty, HirType::Vec { .. })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::vector::{VectorElem, VectorShape};
    use axle_hir_core::verdict::{AccessBytes, HirLenSource};

    use axle_hir::expr::{CallEffect, HirAssignExpr, HirCallExpr, HirExpr};
    use axle_hir::stmt::HirStmt;

    use super::*;

    fn shape() -> VectorShape {
        VectorShape::new(VectorElem::F32, 4)
    }

    fn vector_call(op: VectorOp) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape: shape(), op },
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn body_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    #[test]
    fn test_is_vector_main_body_accepts_a_lone_vector_store() {
        let body = body_of(vec![HirStmt::new(
            HirStmtKind::Expression(vector_call(VectorOp::Store)),
            Span::dummy(),
        )]);
        assert!(is_vector_main_body(&body));
    }

    #[test]
    fn test_is_vector_main_body_rejects_another_vector_op() {
        let body = body_of(vec![HirStmt::new(
            HirStmtKind::Expression(vector_call(VectorOp::Load)),
            Span::dummy(),
        )]);
        assert!(!is_vector_main_body(&body));
    }

    #[test]
    fn test_is_vector_main_body_rejects_a_multi_statement_body() {
        let stmt = || {
            HirStmt::new(
                HirStmtKind::Expression(vector_call(VectorOp::Store)),
                Span::dummy(),
            )
        };
        assert!(!is_vector_main_body(&body_of(vec![stmt(), stmt()])));
    }

    #[test]
    fn test_is_vector_main_body_rejects_an_empty_body() {
        assert!(!is_vector_main_body(&body_of(vec![])));
    }

    /// The reduction fold: `vacc = vacc + <vector addend>`.
    ///
    /// Recognising only the element-wise store left this shape without the
    /// interleave it needs most — its serial chain runs through the accumulator,
    /// so one dependent vector add per iteration is the whole loop.
    #[test]
    fn test_is_vector_main_body_reduction_fold_is_recognised() {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 8,
        };
        let acc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            vec_ty.clone(),
            HirExprKind::Local(LocalId::new(1)),
        );
        let assign = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            vec_ty,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(acc),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        );
        assert!(is_vector_main_body(&body));
    }

    /// The control: a scalar accumulator fold is an ordinary loop body and must
    /// not be boosted. The vector type on the assigned value is the whole
    /// discriminator — without it, every `acc = acc + x` loop in the language
    /// would claim the interleave.
    #[test]
    fn test_is_vector_main_body_scalar_fold_is_not_recognised() {
        let acc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(1)),
        );
        let assign = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(acc),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        );
        assert!(!is_vector_main_body(&body));
    }

    /// A tail value makes the body more than the rewrite's one statement, even
    /// when that statement is the vector store itself.
    #[test]
    fn test_is_vector_main_body_with_a_tail_value_is_rejected() {
        let mut body = body_of(vec![HirStmt::new(
            HirStmtKind::Expression(vector_call(VectorOp::Store)),
            Span::dummy(),
        )]);
        body.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        )));
        assert!(!is_vector_main_body(&body));
    }

    /// A vector value written into an element is an element store, not the
    /// reduction fold: only an assignment to a whole local is the fold.
    #[test]
    fn test_is_vector_main_body_vector_store_through_an_index_is_rejected() {
        let vec_ty = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 8,
        };
        let receiver = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Local(LocalId::new(1)),
        );
        let index_store = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            vec_ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(receiver),
                    idx: Box::new(HirExpr::new(
                        HirNodeId::new(3),
                        Span::dummy(),
                        HirType::I64,
                        HirExprKind::IntLiteral(0),
                    )),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(HirExpr::new(
                    HirNodeId::new(2),
                    Span::dummy(),
                    vec_ty,
                    HirExprKind::Local(LocalId::new(2)),
                )),
            }),
        );
        let body = body_of(vec![HirStmt::new(
            HirStmtKind::Expression(index_store),
            Span::dummy(),
        )]);
        assert!(!is_vector_main_body(&body));
    }

    /// A single call to an ordinary function is not a vector builtin, so a body
    /// holding only that call is not the rewrite's output.
    #[test]
    fn test_is_vector_main_body_call_to_a_plain_function_is_rejected() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let body = body_of(vec![HirStmt::new(
            HirStmtKind::Expression(call),
            Span::dummy(),
        )]);
        assert!(!is_vector_main_body(&body));
    }
}
