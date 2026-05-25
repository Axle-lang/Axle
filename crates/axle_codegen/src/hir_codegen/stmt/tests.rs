//! Integration tests for HIR statement lowering.

use super::super::compile_hir_to_module;
use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
    HirType,
};
use inkwell::context::Context;

fn bool_lit(b: bool) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::BoolLiteral(b),
    )
}
fn int_lit(v: i64) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn run(f: HirFunction) {
    let ctx = Context::create();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
    m.verify().expect("valid IR");
}

fn mk(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: axle_hir::FunctionId::new(0),
        name: name.into(),
        params: vec![],
        return_type: ret,
        body: HirBlock::new(stmts, Span::dummy()),
        throws: vec![],
        is_async: false,
        is_native: false,
        locals: vec![],
        span: Span::dummy(),
        fp_mode: axle_hir::FpMode::default(),
        may_throw: false,
        uses_arena: false,
        ctor_inits_all: false,
        effective_return_type: HirType::Unit,
        inline_hint: axle_hir::InlineHint::default(),
        link_name: None,
    }
}

#[test]
fn if_then_else_returns_each_branch() {
    // fn f() : i32 { if true { return 1; } else { return 2; } }
    let stmts = vec![HirStmt::new(
        HirStmtKind::If(axle_hir::HirIfStmt {
            condition: bool_lit(true),
            then_block: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(int_lit(1))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            else_block: Some(HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(int_lit(2))),
                    Span::dummy(),
                )],
                Span::dummy(),
            )),
            else_if: None,
        }),
        Span::dummy(),
    )];
    run(mk("f", HirType::I32, stmts));
}

#[test]
fn while_with_break_compiles() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: bool_lit(true),
                body: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
                    Span::dummy(),
                ),
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
    ];
    run(mk("f", HirType::I32, stmts));
}

/// `for-of` over a non-Range iterable is rejected with
/// `CodegenError::Unsupported`. Iterator protocol lowering is pending.
#[test]
fn for_of_non_range_is_rejected_with_unsupported() {
    use crate::error::CodegenError;
    use axle_hir::{HirForOfStmt, HirForPattern, LocalId};

    let iterable = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        // Anything that is NOT `HirType::Range(_)` triggers the
        // rejection path. An I32 expression stands in for any
        // user-supplied non-range value.
        HirType::I32,
        HirExprKind::IntLiteral(0),
    );
    let stmts = vec![HirStmt::new(
        HirStmtKind::ForOf(HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(0)),
            iterable,
            body: HirBlock::new(vec![], Span::dummy()),
            vectorize_hint: None,
            arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            has_outer_continue: false,
        }),
        Span::dummy(),
    )];
    let f = mk("f", HirType::Unit, stmts);

    let ctx = Context::create();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let errs =
        compile_hir_to_module(&hir, &ctx, "t").expect_err("non-range for-of must be rejected");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Unsupported { .. })),
        "expected at least one CodegenError::Unsupported, got {:?}",
        errs
    );
}

#[test]
fn do_while_with_continue_compiles() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::DoWhile(axle_hir::HirDoWhileStmt {
                body: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
                    Span::dummy(),
                ),
                condition: bool_lit(false),
                vectorize_hint: None,
                arena_per_iteration: false,
                unroll_directive: axle_hir::LoopUnrollDirective::Inherit,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
    ];
    run(mk("f", HirType::I32, stmts));
}
