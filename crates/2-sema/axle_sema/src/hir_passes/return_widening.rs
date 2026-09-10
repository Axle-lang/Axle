//! Wrap return expressions in an implicit-widening `Cast` when the
//! return value's numeric type differs from the enclosing function's
//! declared return type.
//!
//! Runs after [`crate::hir_checks::return_type::check`] so diagnostics
//! already fired for non-assignable shapes (E0001). Acts only on
//! pairs the assignability rule accepted but didn't normalise — i.e.
//! widening / narrowing across `i8 / i16 / i32 / i64 / f32 / f64`.
//!
//! Without this pass, codegen would receive `return i32_val;` against
//! an `i64` return slot and emit `ret i32 %x` inside an `i64 @f`
//! body, which the LLVM verifier rejects. Normalising the tree in sema
//! keeps codegen a transcriber that emits the return value verbatim.
//!
//! Both shapes are covered:
//!   - explicit `HirStmtKind::Return(Some(e))`
//!   - tail-expression body (`HirBlock::result`) when the function
//!     is tail-returning (`!Unit` declared return + non-Unit tail)
//!
//! `f.return_type` (the user-declared shape) drives the widening
//! target — never `effective_return_type`. The `void main → i32 main`
//! promotion is a codegen-only zero substitution; sema-side return
//! statements compare against the source-declared type.

use axle_hir::visitor::{walk_hir_block_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{HirBlock, HirProgram, HirStmt, HirStmtKind, HirType, NodeIdAllocator};

use crate::hir_builder::expr::dispatch::calls::wrap_implicit_widening;

/// Insert implicit-widening casts on every return path whose value type
/// differs from the declared return type.
pub fn run(program: &mut HirProgram) {
    // Each inserted `Cast` wraps the return value as its child, so both need
    // their own id; the detached allocator is the mint path available while
    // `program.functions` is borrowed.
    let mut ids = program.take_node_id_allocator();
    for f in &mut program.functions {
        // Native FFI shims have no body to rewrite.
        if f.is_native {
            continue;
        }
        let return_ty = f.return_type.clone();
        widen_returns(&mut ids, &mut f.body, &return_ty);
    }
    // Lambdas live in their own table (`program.lambdas`) and carry the same
    // declared-return-vs-body-value numeric mismatch. Without this, codegen
    // would emit `ret i32` inside an `i64` lambda body — the LLVM verifier
    // rejects it. The sibling numeric-normalisation passes (`const_fold`,
    // `slot_class`, `prim_bound_dispatch`, …) walk `program.lambdas` too.
    for l in &mut program.lambdas {
        let return_ty = l.return_type.clone();
        widen_returns(&mut ids, &mut l.body, &return_ty);
    }
    program.restore_node_id_allocator(ids);
}

/// Insert implicit-widening casts on every return path of one body — an
/// explicit `Return(Some(e))` and a tail-expression `result` — whose value
/// type differs from `return_ty`. A `Unit` return can't widen, so it is a
/// no-op.
fn widen_returns(ids: &mut NodeIdAllocator, body: &mut HirBlock, return_ty: &HirType) {
    if matches!(return_ty, HirType::Unit) {
        return;
    }
    let mut walker = ReturnWidener { ids, return_ty };
    walker.visit_block(body);
    if let Some(tail) = body.result.as_mut() {
        wrap_implicit_widening(ids, tail, return_ty);
    }
}

struct ReturnWidener<'a> {
    ids: &'a mut NodeIdAllocator,
    return_ty: &'a HirType,
}

impl<'a> HirVisitMut for ReturnWidener<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &mut stmt.kind {
            wrap_implicit_widening(self.ids, e, self.return_ty);
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::LambdaId;

    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{CastKind, HirExpr, HirExprKind, HirFunction, HirNodeId};

    fn int_lit(ty: HirType, v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(v),
        )
    }

    fn program_returning(return_type: HirType, body: HirBlock) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            return_type,
            body,
            ..Default::default()
        });
        p
    }

    fn return_block(e: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(e)), Span::dummy())],
            Span::dummy(),
        )
    }

    #[test]
    fn test_run_i32_return_in_i64_fn_wrapped_in_widening_cast() {
        // fn f() : i64 { return 7_i32; }  →  return (i64) 7_i32;
        let mut p = program_returning(HirType::I64, return_block(int_lit(HirType::I32, 7)));
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected the return statement");
        };
        assert_eq!(
            e.ty,
            HirType::I64,
            "the wrapper carries the declared return type"
        );
        let HirExprKind::Cast(c) = &e.kind else {
            panic!("expected a widening Cast wrapper around the return value");
        };
        assert!(matches!(c.kind, CastKind::IntWidening));
        assert_eq!(c.to, HirType::I64);
        assert_eq!(c.expr.ty, HirType::I32, "the original operand is preserved");
        assert!(matches!(c.expr.kind, HirExprKind::IntLiteral(7)));
    }

    #[test]
    fn test_run_matching_return_type_left_intact() {
        // The value already has the declared type — a spurious Cast here
        // would hand codegen a same-width `trunc`/`sext`, so none is added.
        let mut p = program_returning(HirType::I64, return_block(int_lit(HirType::I64, 7)));
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected the return statement");
        };
        assert!(
            matches!(e.kind, HirExprKind::IntLiteral(7)),
            "no cast inserted on an already-conforming return"
        );
        assert_eq!(e.ty, HirType::I64);
    }

    /// A lambda `() : i64 { return 7_i32; }` must be widened exactly like a
    /// free function — it lives in `program.lambdas`, which the pass now
    /// walks too. Without it codegen emits `ret i32` in an `i64` lambda body.
    #[test]
    fn test_run_lambda_i32_return_in_i64_lambda_widened() {
        let mut p = HirProgram::new();
        p.lambdas.push(axle_hir::HirLambda {
            id: LambdaId::new(0),
            params: Vec::new(),
            return_type: HirType::I64,
            body: return_block(int_lit(HirType::I32, 7)),
            is_async: false,
            span: Span::dummy(),
        });
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.lambdas[0].body.stmts[0].kind else {
            panic!("expected the return statement");
        };
        let HirExprKind::Cast(c) = &e.kind else {
            panic!("expected a widening Cast wrapper around the lambda return");
        };
        assert!(matches!(c.kind, CastKind::IntWidening));
        assert_eq!(e.ty, HirType::I64, "the wrapper carries the declared type");
    }

    #[test]
    fn test_run_tail_expression_widened_to_declared_type() {
        // Tail-returning body: the `HirBlock::result` path must widen too,
        // or codegen would `ret i32` inside an `i64` function.
        let body = HirBlock::with_result(Vec::new(), int_lit(HirType::I32, 7), Span::dummy());
        let mut p = program_returning(HirType::I64, body);
        run(&mut p);
        let tail = p.functions[0]
            .body
            .result
            .as_ref()
            .expect("the tail expression is kept in place");
        assert_eq!(tail.ty, HirType::I64);
        assert!(
            matches!(&tail.kind, HirExprKind::Cast(c) if matches!(c.kind, CastKind::IntWidening)),
            "the tail value is wrapped in a widening cast"
        );
    }
}
