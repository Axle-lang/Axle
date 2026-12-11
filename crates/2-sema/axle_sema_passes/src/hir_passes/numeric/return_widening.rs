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
//! A return into a **tagged** `T | null` (a payload with no spare bit pattern
//! for `null`, carried as a `{ present, value }` pair) is wrapped too, in a
//! `NullableWrap` cast, whether the value is a `T` or the `null` literal.
//!
//! Lowering wraps where the slot is known to be tagged, which a generic body
//! is not: `return null` in `fn get() : T | null` only becomes a tagged return
//! once `T` is `i64`. This pass runs on the instantiated body, so the return
//! reaches codegen already in the shape its signature declares.
//!
//! `f.return_type` (the user-declared shape) drives the widening
//! target — never `effective_return_type`. The `void main → i32 main`
//! promotion is a codegen-only zero substitution; sema-side return
//! statements compare against the source-declared type.

use std::collections::HashSet;

use axle_hir_core::ty::{nullable, HirType};

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_stmt_mut, HirVisitMut};

/// Insert implicit-widening casts on every return path whose value type
/// differs from the declared return type.
pub fn run(program: &mut HirProgram) {
    // Each inserted `Cast` wraps the return value as its child, so both need
    // their own id; the detached allocator is the mint path available while
    // the function table is borrowed.
    let mut ids = program.take_node_id_allocator();
    let tagged_users = program.tagged_nullable_user_ids();
    for f in program.iter_user_functions_mut() {
        let slot = ReturnSlot::of(&f.return_type, &tagged_users);
        widen_returns(&mut ids, &mut f.body, slot);
    }
    // Lambdas carry the same declared-return-vs-body-value mismatch; unhandled,
    // codegen emits `ret i32` in an `i64` body and the LLVM verifier rejects
    // it. The sibling numeric-normalisation passes walk `program.lambdas` too.
    for l in &mut program.lambdas {
        let slot = ReturnSlot::of(&l.return_type, &tagged_users);
        widen_returns(&mut ids, &mut l.body, slot);
    }
    program.restore_node_id_allocator(ids);
}

/// The declared return type of one body, with what a returned value owes it.
#[derive(Clone)]
struct ReturnSlot {
    ty: HirType,
    lift: NullableLift,
}

/// Whether a value returned into the slot must be lifted into the tagged
/// `{ present, value }` pair.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NullableLift {
    /// The slot is a `T | null` over a payload laid out inline.
    Owed,
    /// The slot is not nullable, or `null` is its payload's null pointer.
    NotOwed,
}

impl ReturnSlot {
    fn of(return_ty: &HirType, tagged_users: &HashSet<u32>) -> Self {
        let lift = match return_ty {
            HirType::Nullable(inner) if nullable::is_tagged(inner, tagged_users) => {
                NullableLift::Owed
            }
            _ => NullableLift::NotOwed,
        };
        Self {
            ty: return_ty.clone(),
            lift,
        }
    }

    /// Bring one returned value to the slot: its width first, then the pair.
    fn settle(&self, ids: &mut NodeIdAllocator, value: &mut HirExpr) {
        value.widen_into(ids, &self.ty);
        if self.lift == NullableLift::Owed {
            value.lift_into_nullable(ids, &self.ty);
        }
    }
}

/// Settle every return path of one body — an explicit `Return(Some(e))` and a
/// tail-expression `result` — against `slot`. A `Unit` return has no value to
/// settle.
fn widen_returns(ids: &mut NodeIdAllocator, body: &mut HirBlock, slot: ReturnSlot) {
    if matches!(slot.ty, HirType::Unit) {
        return;
    }
    let mut walker = ReturnWidener { ids, slot: &slot };
    walker.visit_block(body);
    if let Some(tail) = body.result.as_mut() {
        slot.settle(walker.ids, tail);
    }
}

struct ReturnWidener<'a> {
    ids: &'a mut NodeIdAllocator,
    slot: &'a ReturnSlot,
}

impl HirVisitMut for ReturnWidener<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &mut stmt.kind {
            self.slot.settle(self.ids, e);
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LambdaId};
    use axle_hir_core::ops::CastKind;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirIfStmt;

    use super::*;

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
        p.lambdas.push(axle_hir::program::HirLambda {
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

    fn bool_lit(value: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(value),
        )
    }

    /// A return inside a branch is settled like a top-level one: the walk
    /// reaches nested blocks, so the branch's value is widened too.
    #[test]
    fn test_run_return_inside_a_branch_is_widened() {
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(true),
                then_block: return_block(int_lit(HirType::I32, 1)),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let mut p = program_returning(HirType::I64, HirBlock::new(vec![branch], Span::dummy()));
        run(&mut p);
        let HirStmtKind::If(taken) = &p.functions[0].body.stmts[0].kind else {
            panic!("the branch is kept");
        };
        let HirStmtKind::Return(Some(e)) = &taken.then_block.stmts[0].kind else {
            panic!("expected the return inside the branch");
        };
        assert!(
            matches!(&e.kind, HirExprKind::Cast(c) if matches!(c.kind, CastKind::IntWidening)),
            "the nested return is wrapped in a widening cast"
        );
    }

    /// A narrowing return wraps its value in a conversion to the declared width.
    /// The check is the target and the cast kind, not the operand.
    #[test]
    fn test_run_i64_return_in_i32_fn_is_wrapped_in_a_narrowing_cast() {
        let mut p = program_returning(HirType::I32, return_block(int_lit(HirType::I64, 7)));
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected the return statement");
        };
        let HirExprKind::Cast(c) = &e.kind else {
            panic!("expected a narrowing Cast wrapper around the return value");
        };
        assert!(
            matches!(
                c.kind,
                CastKind::IntTruncation | CastKind::CheckedIntNarrowing
            ),
            "a narrowing is a truncation, checked or not"
        );
        assert_eq!(c.to, HirType::I32);
    }

    /// `f32` to `f64` is a float widening, not an integer conversion.
    #[test]
    fn test_run_f32_return_in_f64_fn_is_wrapped_in_a_float_widening() {
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F32,
            HirExprKind::FloatLiteral(1.5),
        );
        let mut p = program_returning(HirType::F64, return_block(value));
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected the return statement");
        };
        let HirExprKind::Cast(c) = &e.kind else {
            panic!("expected a float Cast wrapper around the return value");
        };
        assert!(matches!(c.kind, CastKind::FloatWidening));
        assert_eq!(c.to, HirType::F64);
    }

    /// Running the pass again sees a value already at the declared type and
    /// adds no second cast.
    #[test]
    fn test_run_second_pass_adds_no_second_cast() {
        let mut p = program_returning(HirType::I64, return_block(int_lit(HirType::I32, 7)));
        run(&mut p);
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected the return statement");
        };
        let HirExprKind::Cast(c) = &e.kind else {
            panic!("expected a widening Cast wrapper around the return value");
        };
        assert!(
            matches!(c.expr.kind, HirExprKind::IntLiteral(7)),
            "the operand is wrapped once, not Cast(Cast(_))"
        );
    }
}
