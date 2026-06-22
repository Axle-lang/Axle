//! Integration tests for HIR statement lowering.

use crate::hir_codegen::compile_hir_to_module;
use crate::hir_codegen::test_support::fn_from_stmts as mk;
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

/// `current_local` resolves a binding through the per-function
/// positional index (`build_local_index`), which must stay correct
/// when `LocalId`s are **sparse** — a gap in the id space (here 0 and
/// 5) must not alias a neighbouring local. Two `Direct` locals with
/// non-contiguous ids are declared, used, and summed; a wrong index
/// would read the wrong `HirLocal`'s `slot_class` and produce
/// malformed IR (or fail `verify`).
#[test]
fn sparse_local_ids_resolve_to_correct_binding() {
    use axle_hir::{HirLocal, HirVariableDecl, LocalId};

    let decl = |id: u32, init: i64| {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty: HirType::I32,
                init: Some(int_lit(init)),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        )
    };
    let local = |id: u32| HirLocal {
        id: LocalId::new(id),
        name: format!("v{id}"),
        ty: HirType::I32,
        // `Direct` so `current_local` must resolve the exact binding
        // for the no-alloca fast path; a mis-indexed lookup would
        // mis-classify the slot.
        slot_class: axle_hir::SlotClass::Direct,
        ..Default::default()
    };
    let sum = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: axle_hir::ArithOp::Add,
            lhs: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(0)),
            )),
            rhs: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(5)),
            )),
            unified_ty: HirType::I32,
        }),
    );
    let stmts = vec![
        decl(0, 1),
        decl(5, 2),
        HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy()),
    ];
    let mut f = mk("f", HirType::I32, stmts);
    f.locals = vec![local(0), local(5)];
    run(f);
}

/// A `defer` whose body terminates the block (`defer return;`) is a
/// source-legal program: the deferred `return` runs at function exit
/// and supersedes any earlier-source defers. Before the
/// `flush_pending_defers` terminator guard, the second defer was
/// lowered *after* the terminator the first one emitted, producing
/// "Terminator found in the middle of a basic block" at `verify()`.
/// This must now compile and verify cleanly.
#[test]
fn test_defer_with_return_produces_valid_ir() {
    // fn f() : void { defer { return; } defer { return; } }
    let deferred_return = || {
        HirStmt::new(
            HirStmtKind::Defer(Box::new(HirStmt::new(
                HirStmtKind::Return(None),
                Span::dummy(),
            ))),
            Span::dummy(),
        )
    };
    let stmts = vec![deferred_return(), deferred_return()];
    run(mk("f", HirType::Unit, stmts));
}

/// Two `defer` statements flush in LIFO order at function exit. The
/// emitted module must verify (the flush ordering is exercised through
/// the function-exit sweep) — locks that the defer frame drains
/// without leaving the block in a malformed state.
#[test]
fn test_defer_runs_at_function_exit_lifo() {
    // fn f() : void { defer { let _a; } defer { let _b; } }
    use axle_hir::{HirVariableDecl, LocalId};
    let deferred_decl = |id: u32| {
        HirStmt::new(
            HirStmtKind::Defer(Box::new(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(id),
                    name: format!("d{id}"),
                    ty: HirType::I32,
                    init: Some(int_lit(id as i64)),
                    mutability: axle_common::Mutability::Mutable,
                }),
                Span::dummy(),
            ))),
            Span::dummy(),
        )
    };
    let stmts = vec![deferred_decl(0), deferred_decl(1)];
    run(mk("f", HirType::Unit, stmts));
}

/// `HirStmtKind::TryResources` reaching codegen is a sema↔codegen
/// drift (sema's `unsupported_features` rejects it with E0703). The
/// dispatcher must surface a typed `internal_err`.
#[test]
fn test_dispatch_try_resources_returns_internal_err() {
    use crate::error::CodegenError;
    use axle_hir::HirTryResourcesStmt;

    let stmts = vec![HirStmt::new(
        HirStmtKind::TryResources(HirTryResourcesStmt {
            resources: vec![],
            body: HirBlock::new(vec![], Span::dummy()),
        }),
        Span::dummy(),
    )];
    let f = mk("f", HirType::Unit, stmts);
    let ctx = Context::create();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("TryResources reaching codegen must bail out");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "TryResources must produce a typed internal error, got {errs:?}"
    );
}

/// `HirStmtKind::NestedItem(Type)` reaching codegen is a sema↔codegen
/// drift (sema rejects nested types with E0705). The dispatcher must
/// surface a typed `internal_err`.
#[test]
fn test_dispatch_nested_type_returns_internal_err() {
    use crate::error::CodegenError;
    use axle_hir::{NestedItemRef, TypeId};

    let stmts = vec![HirStmt::new(
        HirStmtKind::NestedItem(NestedItemRef::Type(TypeId::new(1))),
        Span::dummy(),
    )];
    let f = mk("f", HirType::Unit, stmts);
    let ctx = Context::create();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("a nested type reaching codegen must bail out");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "NestedItem(Type) must produce a typed internal error, got {errs:?}"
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
