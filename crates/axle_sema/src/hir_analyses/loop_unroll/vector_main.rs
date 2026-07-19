//! Recognise the vector main loop `hir_passes::auto_vectorize` emits.
//!
//! That loop's body is exactly one statement: a `VectorOp::Store` call
//! writing the vectorised right-hand side. Nothing else in the language
//! lowers to that shape — a source-level SIMD store is an expression
//! inside a larger body — so a C-style `for` whose whole body is one
//! vector store is the rewrite's own output.

use axle_hir::{HirBlock, HirCallTarget, HirExprKind, HirStmtKind, VectorOp};

/// `true` when `body` is the single vector store `auto_vectorize` emits
/// as its main-loop body.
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
    let HirExprKind::Call(call) = &e.kind else {
        return false;
    };
    matches!(
        call.target,
        HirCallTarget::VectorBuiltin {
            op: VectorOp::Store,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        CallEffect, HirCallExpr, HirExpr, HirNodeId, HirStmt, HirType, VectorElem, VectorShape,
    };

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
}
