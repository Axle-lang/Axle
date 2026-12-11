//! Integration tests for HIR statement lowering.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::SlotClass;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::CodegenError;
use crate::test_support::fn_from_stmts as mk;

fn bool_lit(b: bool) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::BoolLiteral(b),
    )
}
fn int_lit(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

fn run(f: HirFunction) {
    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
    m.verify().expect("valid IR");
}

#[test]
fn if_then_else_returns_each_branch() {
    // fn f() : i32 { if true { return 1; } else { return 2; } }
    let stmts = vec![HirStmt::new(
        HirStmtKind::If(axle_hir::stmt::HirIfStmt {
            condition: bool_lit(true),
            then_block: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(int_lit(1))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            else_arm: Some(HirElse::Block(HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(int_lit(2))),
                    Span::dummy(),
                )],
                Span::dummy(),
            ))),
        }),
        Span::dummy(),
    )];
    run(mk("f", HirType::I32, stmts));
}

#[test]
fn while_with_break_compiles() {
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
                condition: bool_lit(true),
                body: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
                    Span::dummy(),
                ),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
    ];
    run(mk("f", HirType::I32, stmts));
}

/// A non-`Range` iterable reaching codegen is the shape sema's `range_check`
/// refuses (E0517). Hand-built HIR bypasses that check, which is exactly the
/// drift the arm guards: the answer must be `CodegenError::Internal`, not a
/// user-facing refusal.
#[test]
fn test_for_of_non_range_reports_internal_err() {
    use axle_hir_core::ids::LocalId;

    use axle_hir::stmt::{HirForOfStmt, HirForPattern};

    use crate::error::CodegenError;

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
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
            has_outer_continue: false,
        }),
        Span::dummy(),
    )];
    let f = mk("f", HirType::Unit, stmts);

    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let errs =
        compile_hir_to_module(&hir, &ctx, "t").expect_err("non-range for-of must be rejected");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "expected at least one CodegenError::Internal, got {:?}",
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
    use axle_hir_core::ids::LocalId;

    use axle_hir::program::HirLocal;
    use axle_hir::stmt::HirVariableDecl;

    let decl = |id: u32, init: i128| {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty: HirType::I32,
                init: Some(int_lit(init)),
                mutability: Mutability::Mutable,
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
        slot_class: SlotClass::Direct,
        ..Default::default()
    };
    let sum = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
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
            exactness: Default::default(),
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

/// `HirStmtKind::Defer` reaching codegen is a sema↔codegen drift:
/// `hir_passes::drop_insertion` takes the deferred body over and emits
/// it at every exit of its frame, so a surviving `Defer` means the pass
/// did not run. Lowering it here is the one thing codegen must not do —
/// the only position it could pick is "after the whole body", which is
/// exactly the ordering that frees a resource before the deferred call
/// that reads it. The dispatcher must surface a typed `internal_err`.
#[test]
fn test_dispatch_defer_returns_internal_err() {
    let stmts = vec![HirStmt::new(
        HirStmtKind::Defer(Box::new(HirStmt::new(
            HirStmtKind::Return(None),
            Span::dummy(),
        ))),
        Span::dummy(),
    )];
    let f = mk("f", HirType::Unit, stmts);
    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let errs =
        compile_hir_to_module(&hir, &ctx, "t").expect_err("Defer reaching codegen must bail out");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "Defer must produce a typed internal error, got {errs:?}"
    );
}

/// `HirStmtKind::NestedItem(Type)` reaching codegen is a sema↔codegen
/// drift (sema rejects nested types with E0705). The dispatcher must
/// surface a typed `internal_err`.
#[test]
fn test_dispatch_nested_type_returns_internal_err() {
    use axle_hir_core::ids::TypeId;

    use axle_hir::stmt::NestedItemRef;

    let stmts = vec![HirStmt::new(
        HirStmtKind::NestedItem(NestedItemRef::Type(TypeId::new(1))),
        Span::dummy(),
    )];
    let f = mk("f", HirType::Unit, stmts);
    let ctx = Context::new();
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
            HirStmtKind::DoWhile(axle_hir::stmt::HirDoWhileStmt {
                body: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
                    Span::dummy(),
                ),
                condition: bool_lit(false),
                meta: Default::default(),
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Return(Some(int_lit(0))), Span::dummy()),
    ];
    run(mk("f", HirType::I32, stmts));
}

/// Lowers `f`, verifies the module and returns its IR text.
fn ir_of(f: HirFunction) -> String {
    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
    m.verify().expect("valid IR");
    m.ir_text()
}

/// Lowers `f` and returns the errors it must produce.
fn errors_of(f: HirFunction) -> Vec<CodegenError> {
    let ctx = Context::new();
    let mut hir = HirProgram::new();
    hir.push_function(f);
    compile_hir_to_module(&hir, &ctx, "t").expect_err("the function must fail to lower")
}

/// `let dead : i32 = 2;`, the store a dead statement would leave behind.
fn dead_let_two() -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
            local: axle_hir_core::ids::LocalId::new(0),
            name: "dead".into(),
            ty: HirType::I32,
            init: Some(int_lit(2)),
            mutability: Mutability::Mutable,
        }),
        Span::dummy(),
    )
}

/// `while (true) { body }`.
fn while_true(body: HirBlock) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
            condition: bool_lit(true),
            body,
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

/// A block stops at its terminator: the `let` after `return` is never lowered,
/// so its store cannot follow the `ret`.
#[test]
fn test_lower_block_drops_a_let_after_return() {
    let stmts = vec![
        HirStmt::new(HirStmtKind::Return(Some(int_lit(1))), Span::dummy()),
        dead_let_two(),
    ];
    let ir = ir_of(mk("f", HirType::I32, stmts));
    assert!(ir.contains("ret i32 1"), "IR was:\n{ir}");
    assert!(
        !ir.contains("store i32 2"),
        "a statement after a return must not be lowered — IR was:\n{ir}"
    );
}

/// The same stop applies to a `break` inside a loop body.
#[test]
fn test_lower_block_drops_a_let_after_break_in_a_while() {
    let body = HirBlock::new(
        vec![
            HirStmt::new(HirStmtKind::Break, Span::dummy()),
            dead_let_two(),
        ],
        Span::dummy(),
    );
    let ir = ir_of(mk("f", HirType::Unit, vec![while_true(body)]));
    assert!(
        !ir.contains("store i32 2"),
        "a statement after a break must not be lowered — IR was:\n{ir}"
    );
}

/// `break` outside any loop is drift: sema rejects it, so codegen must answer
/// with a typed internal error.
#[test]
fn test_break_outside_loop_is_internal_err() {
    let errs = errors_of(mk(
        "f",
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
    ));
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "got {errs:?}"
    );
}

/// `continue` outside any loop is drift in the same way as `break`.
#[test]
fn test_continue_outside_loop_is_internal_err() {
    let errs = errors_of(mk(
        "f",
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
    ));
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "got {errs:?}"
    );
}

/// The preheader enters `while.header`, and the `continue` is the only other edge
/// into it: the body ends there, so the latch emits no second branch.
#[test]
fn test_continue_in_while_branches_back_to_the_header() {
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
        Span::dummy(),
    );
    let ir = ir_of(mk("f", HirType::Unit, vec![while_true(body)]));
    assert_eq!(
        ir.matches("br label %while.header").count(),
        2,
        "the preheader and the continue each branch to the header — IR was:\n{ir}"
    );
}

/// `break` is the one unconditional edge into `while.exit`: the header reaches
/// the exit through a conditional branch, which this text does not match.
#[test]
fn test_break_in_while_branches_to_the_exit() {
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
        Span::dummy(),
    );
    let ir = ir_of(mk("f", HirType::Unit, vec![while_true(body)]));
    assert_eq!(
        ir.matches("br label %while.exit").count(),
        1,
        "the break must be the unconditional edge to the exit — IR was:\n{ir}"
    );
}

/// In a `do`-`while`, `continue` goes to the post-body test, not to the body.
#[test]
fn test_continue_in_do_while_branches_to_the_condition() {
    let body = HirBlock::new(
        vec![HirStmt::new(HirStmtKind::Continue, Span::dummy())],
        Span::dummy(),
    );
    let stmts = vec![HirStmt::new(
        HirStmtKind::DoWhile(axle_hir::stmt::HirDoWhileStmt {
            body,
            condition: bool_lit(true),
            meta: Default::default(),
        }),
        Span::dummy(),
    )];
    let ir = ir_of(mk("f", HirType::Unit, stmts));
    assert_eq!(
        ir.matches("br label %do.cond").count(),
        1,
        "the continue must branch to do.cond — IR was:\n{ir}"
    );
}

/// The error statement is never a lowerable shape: reaching codegen is sema
/// drift, which must surface as a typed internal error.
#[test]
fn test_error_stmt_reaching_codegen_is_internal_err() {
    let errs = errors_of(mk(
        "f",
        HirType::Unit,
        vec![HirStmt::new(HirStmtKind::Error, Span::dummy())],
    ));
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "got {errs:?}"
    );
}
