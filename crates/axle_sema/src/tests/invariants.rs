//! Structural invariants on the typed program.
//!
//! Exercises the post-analyze invariant that every HIR expression
//! carries a concrete `HirType` (not an `Option`) and guards against
//! span-collision bugs: two HIR expressions sharing `span.start` must
//! carry distinct resolved types.

use super::analyze_code;
use crate::error::ErrorCode;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram, HirStmtKind, HirType};

// ─── HIR walker helpers ────────────────────────────────────────────────────

fn find_hir_expr<'a, F>(hir: &'a HirProgram, pred: &F) -> Option<&'a HirExpr>
where
    F: Fn(&HirExpr) -> bool,
{
    for f in &hir.functions {
        if let Some(e) = find_in_hir_block(&f.body, pred) {
            return Some(e);
        }
    }
    None
}

fn find_in_hir_block<'a, F>(block: &'a HirBlock, pred: &F) -> Option<&'a HirExpr>
where
    F: Fn(&HirExpr) -> bool,
{
    for s in &block.stmts {
        if let Some(e) = find_in_hir_stmt(s, pred) {
            return Some(e);
        }
    }
    if let Some(r) = &block.result {
        if let Some(e) = find_in_hir_expr(r, pred) {
            return Some(e);
        }
    }
    None
}

fn find_in_hir_stmt<'a, F>(stmt: &'a axle_hir::HirStmt, pred: &F) -> Option<&'a HirExpr>
where
    F: Fn(&HirExpr) -> bool,
{
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => v.init.as_ref().and_then(|e| find_in_hir_expr(e, pred)),
        HirStmtKind::Expression(e) => find_in_hir_expr(e, pred),
        HirStmtKind::Return(Some(e)) => find_in_hir_expr(e, pred),
        HirStmtKind::Block(b) => find_in_hir_block(b, pred),
        HirStmtKind::If(i) => find_in_hir_expr(&i.condition, pred)
            .or_else(|| find_in_hir_block(&i.then_block, pred))
            .or_else(|| {
                i.else_block
                    .as_ref()
                    .and_then(|b| find_in_hir_block(b, pred))
            })
            .or_else(|| i.else_if.as_ref().and_then(|s| find_in_hir_stmt(s, pred))),
        _ => None,
    }
}

fn find_in_hir_expr<'a, F>(expr: &'a HirExpr, pred: &F) -> Option<&'a HirExpr>
where
    F: Fn(&HirExpr) -> bool,
{
    if pred(expr) {
        return Some(expr);
    }
    match &expr.kind {
        HirExprKind::ArithBinary(b) => {
            find_in_hir_expr(&b.lhs, pred).or_else(|| find_in_hir_expr(&b.rhs, pred))
        }
        HirExprKind::CmpBinary(b) => {
            find_in_hir_expr(&b.lhs, pred).or_else(|| find_in_hir_expr(&b.rhs, pred))
        }
        HirExprKind::LogicBinary(b) => {
            find_in_hir_expr(&b.lhs, pred).or_else(|| find_in_hir_expr(&b.rhs, pred))
        }
        HirExprKind::BitBinary(b) => {
            find_in_hir_expr(&b.lhs, pred).or_else(|| find_in_hir_expr(&b.rhs, pred))
        }
        HirExprKind::RangeBinary(b) => {
            find_in_hir_expr(&b.lo, pred).or_else(|| find_in_hir_expr(&b.hi, pred))
        }
        HirExprKind::StringConcat { parts } => parts.iter().find_map(|p| find_in_hir_expr(p, pred)),
        HirExprKind::Unary(u) => find_in_hir_expr(&u.operand, pred),
        HirExprKind::Field(f) => find_in_hir_expr(&f.receiver, pred),
        HirExprKind::Index(i) => {
            find_in_hir_expr(&i.receiver, pred).or_else(|| find_in_hir_expr(&i.idx, pred))
        }
        _ => None,
    }
}

// Collect every top-level let-initializer across all functions.
fn collect_let_inits(hir: &HirProgram) -> Vec<&HirExpr> {
    let mut out = Vec::new();
    for f in &hir.functions {
        for s in &f.body.stmts {
            if let HirStmtKind::VariableDecl(v) = &s.kind {
                if let Some(init) = &v.init {
                    out.push(init);
                }
            }
        }
    }
    out
}

// ============ RESOLVED_TYPE INVARIANT TESTS ============
//
// These tests verify the post-analyze invariant: every HirExpr has a
// concrete `HirType` (not an `Option`). They also protect against the
// span-collision class of bugs: two expressions sharing `span.start`
// must carry distinct types — an invariant trivially upheld by the
// HIR because types live on each node by construction.

#[test]
fn test_resolved_type_populated_on_literals() {
    // Return `x` so the DCE pass keeps the let-binding alive — the
    // invariant we're testing is that the literal node carries
    // `HirType::I32`, which is meaningless once DCE has dropped the
    // surrounding decl.
    let tp = analyze_code("fn main() : i32 { let x : i32 = 42; return x; }").unwrap();
    let lit = find_hir_expr(&tp, &|e| matches!(e.kind, HirExprKind::IntLiteral(_)))
        .expect("int literal not found in HIR");
    assert_eq!(lit.ty, HirType::I32);
}

#[test]
fn test_resolved_type_populated_on_binary() {
    // The const-folder collapses `1 + 2` to `IntLiteral(3)` before
    // codegen — assert the literal carries the expected I32 type so
    // the underlying invariant (every HirExpr has a resolved type)
    // still holds end-to-end. A non-foldable shape covers the
    // ArithBinary path: see `test_resolved_type_on_unfoldable_binary`.
    let tp = analyze_code("fn main() : i32 { let x : i32 = 1 + 2; return x; }").unwrap();
    let lit = find_hir_expr(&tp, &|e| matches!(e.kind, HirExprKind::IntLiteral(3)))
        .expect("folded literal not found in HIR");
    assert_eq!(lit.ty, HirType::I32);
}

#[test]
fn test_resolved_type_on_unfoldable_binary() {
    // A binary involving a parameter survives const-folding because
    // `try_eval` refuses anything that depends on a binding.
    let tp = analyze_code("fn add(n : i32) : i32 { return n + 1; }").unwrap();
    let bin = find_hir_expr(&tp, &|e| matches!(e.kind, HirExprKind::ArithBinary(_)))
        .expect("arith binary not found in HIR");
    assert_eq!(bin.ty, HirType::I32);
}

/// A Binary and its left operand share `span.start`, yet each
/// `HirExpr` carries its own `ty`, so no collision is possible.
///
/// The const-folder collapses pure literal arithmetic before this
/// invariant runs — using a parameter on the i32 side keeps the
/// ArithBinary alive so the per-operand typing assertion still has
/// a structural target.
#[test]
fn test_no_type_collision_on_same_span_start() {
    // Return uses both bindings so DCE keeps the surrounding decls.
    let tp = analyze_code(
        "fn run(n : i32) : i32 { let x : i32 = n + 2; let y : string = \"a\" + \"b\"; \
         Console.println(y); return x; }",
    )
    .unwrap();

    let inits = collect_let_inits(&tp);
    assert_eq!(inits.len(), 2, "expected two variable initializers");

    let i32_bin = inits[0];
    let str_bin = inits[1];
    assert_eq!(i32_bin.ty, HirType::I32);
    // String concat is its own HIR variant carrying HirType::String.
    assert!(
        matches!(str_bin.kind, HirExprKind::StringConcat { .. })
            || matches!(str_bin.kind, HirExprKind::ArithBinary(_)),
        "expected a binary-shaped expr, got {:?}",
        str_bin.kind
    );
    assert_eq!(str_bin.ty, HirType::String);

    // Left operand of the i32 binary carries its own type.
    if let HirExprKind::ArithBinary(b) = &i32_bin.kind {
        assert_eq!(b.lhs.ty, HirType::I32);
    } else {
        panic!("expected ArithBinary for i32 init, got {:?}", i32_bin.kind);
    }
    // First operand of the string binary is a string literal.
    match &str_bin.kind {
        HirExprKind::StringConcat { parts } => {
            assert!(!parts.is_empty());
            assert_eq!(parts[0].ty, HirType::String);
        }
        HirExprKind::ArithBinary(b) => assert_eq!(b.lhs.ty, HirType::String),
        other => panic!("expected a binary for string init, got {:?}", other),
    }
}

/// E1 regression: the outer function's return-type must be restored
/// after a nested function has been analysed. Before E1, the flat
/// `current_function_return_type: Option<AxleType>` was overwritten
/// by the nested function and left `None` for the outer body.
#[test]
fn test_nested_function_preserves_outer_return_type() {
    // Outer returns i32, inner returns void; the outer `return 1;` must
    // still validate as i32 even though inner was analysed in between.
    let result = analyze_code(
        "fn outer() : i32 { \
               fn inner() : void { } \
               inner(); \
               return 1; \
             }",
    );
    assert!(result.is_ok(), "expected ok, got {:?}", result);
}

/// G2: consuming an `own<T>` parameter twice via two `own<T>`
/// argument transfers must produce a flow-sensitive ownership
/// error (E0501 use-after-consume). Plain reads of an `own<T>`
/// param do *not* count as consumes — the flow tracker only
/// transitions a binding to `Consumed` when it crosses an
/// `OwnershipKind::Owned` callee parameter (see
/// `flow::diagnostics::apply_call_consume`).
#[test]
fn test_owned_param_consumed_twice_rejected() {
    let result = analyze_code(
        "fn drop(x : own<i32>) : void { } \
         fn caller(x : own<i32>) : void { drop(x); drop(x); }",
    );
    assert!(
        result.is_err(),
        "expected E0501 use-after-consume, got {:?}",
        result
    );
    let errs = result.unwrap_err();
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0501),
        "expected E0501 in {:?}",
        errs
    );
}

/// T9: `mut<T>` parameter never mutated → diagnostic.
#[test]
fn test_mut_param_never_mutated_rejected() {
    let result = analyze_code("fn f(x : mut<i32>) : void { let a : i32 = x; }");
    assert!(result.is_err(), "expected mut<> warning, got {:?}", result);
    let errs = result.unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("never mutated")),
        "expected 'never mutated' diagnostic in {:?}",
        errs
    );
}

/// T9: `mut<T>` parameter assigned to in the body is accepted.
#[test]
fn test_mut_param_mutated_ok() {
    let result = analyze_code("fn f(x : mut<i32>) : void { x = 42; }");
    assert!(result.is_ok(), "expected ok, got {:?}", result);
}

/// T5: non-void function with an if/else where only one branch
/// returns must be rejected (missing return on the other path).
#[test]
fn test_if_only_one_branch_returns_rejected() {
    let result = analyze_code("fn f(x : boolean) : i32 { if (x) { return 1; } }");
    assert!(
        result.is_err(),
        "expected missing-return error, got {:?}",
        result
    );
    let errs = result.unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("missing a return")),
        "expected missing-return diagnostic in {:?}",
        errs
    );
}

/// T5: if/else where both branches return is accepted.
#[test]
fn test_if_else_both_branches_return_ok() {
    let result =
        analyze_code("fn f(x : boolean) : i32 { if (x) { return 1; } else { return 2; } }");
    assert!(result.is_ok(), "expected ok, got {:?}", result);
}

/// T2: duplicate parameter names raise exactly one diagnostic,
/// regardless of how many passes the analyzer runs.
#[test]
fn test_duplicate_param_names_emit_one_error() {
    let result = analyze_code("fn f(x : i32, x : i32) : void { }");
    assert!(result.is_err());
    let errs = result.unwrap_err();
    let dup_errors: Vec<_> = errs
        .iter()
        .filter(|e| e.message.contains("Duplicate parameter name"))
        .collect();
    assert_eq!(
        dup_errors.len(),
        1,
        "expected exactly one duplicate-param error, got {:?}",
        errs
    );
}

/// G2: using an `own<T>` parameter exactly once is fine.
#[test]
fn test_owned_param_used_once_ok() {
    let result = analyze_code("fn take(x : own<i32>) : void { let a : i32 = x; }");
    assert!(result.is_ok(), "expected ok, got {:?}", result);
}

#[test]
fn test_resolved_type_populated_on_identifier() {
    // `b` is read by the return so DCE keeps both decls alive.
    let tp =
        analyze_code("fn main() : i32 { let a : i32 = 7; let b : i32 = a; return b; }").unwrap();
    // In HIR, reading a local is `HirExprKind::Local`. Find the one
    // referencing `a` (the read, not the decl).
    let id = find_hir_expr(&tp, &|e| matches!(e.kind, HirExprKind::Local(_)))
        .expect("local read not found in HIR");
    assert_eq!(id.ty, HirType::I32);
}
