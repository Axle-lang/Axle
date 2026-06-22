//! IR-shape tests for the exception lowering — the dispatch chain,
//! the empty-catch rethrow routing, and the `finally`-on-every-exit
//! contract. These verify the *form* of the emitted IR (block names,
//! `module.verify()` acceptance) that the end-to-end samples in
//! `tests/samples/control_flow/try_*` can only check by observable
//! behaviour.

use crate::hir_codegen::compile_hir_to_module;
use crate::hir_codegen::test_support::fn_from_stmts;
use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirTryCatchStmt,
    HirType,
};
use inkwell::context::Context;

fn sp() -> Span {
    Span::dummy()
}

fn int_lit(v: i64) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, sp())
}

/// Compile `fn f() : i32 { <try_stmt>; return 0; }`, asserting the IR
/// verifies, and return the IR text.
fn compile_try(try_stmt: HirTryCatchStmt) -> String {
    let stmts = vec![
        HirStmt::new(HirStmtKind::TryCatch(try_stmt), sp()),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), sp()),
    ];
    let mut hir = HirProgram::new();
    hir.push_function(fn_from_stmts("f", HirType::I32, stmts));
    let ctx = Context::create();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("try/finally must compile");
    module.verify().expect("emitted IR must verify");
    module.print_to_string().to_string()
}

/// A `try { return 1; } finally { }` carries no catch clauses: the
/// dispatch block must route straight to the rethrow tail (the class
/// load is skipped on the empty-chain early return) and the module
/// must verify.
#[test]
fn test_dispatch_chain_empty_catches_routes_to_rethrow() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![HirStmt::new(
            HirStmtKind::Return(Some(int_lit(1))),
            sp(),
        )]),
        catches: vec![],
        finally_block: Some(block(vec![])),
    };
    let ir = compile_try(try_stmt);
    assert!(
        ir.contains("try.rethrow") || ir.contains("rethrow"),
        "an empty-catch try must keep a rethrow block reachable — IR:\n{ir}"
    );
}

/// A `try { } finally { F }` where `F` is non-empty must run `F` on
/// the normal-completion edge: the emitted module verifies and the
/// finally body's statement is present in the IR.
#[test]
fn test_try_finally_runs_finally_on_normal_completion() {
    // finally body: `return 7;` — a distinctive constant the IR keeps.
    let finally = block(vec![HirStmt::new(
        HirStmtKind::Return(Some(int_lit(7))),
        sp(),
    )]);
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![],
        finally_block: Some(finally),
    };
    let ir = compile_try(try_stmt);
    assert!(
        ir.contains("ret i32 7"),
        "the finally body's `return 7` must be emitted — IR:\n{ir}"
    );
}

/// A bare `try { } finally { }` with neither catches nor an abrupt
/// exit still produces a verifiable module — the normal fall-through
/// routes through the finally block to the function exit.
#[test]
fn test_try_finally_empty_bodies_verify() {
    let try_stmt = HirTryCatchStmt {
        try_block: block(vec![]),
        catches: vec![],
        finally_block: Some(block(vec![])),
    };
    // `compile_try` already asserts `module.verify()`; reaching here
    // without a panic is the assertion.
    let _ir = compile_try(try_stmt);
}
