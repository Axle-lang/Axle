//! Structural invariants on the typed program.
//!
//! Exercises the post-analyze invariant that every HIR expression
//! carries a concrete `HirType` (not an `Option`) and guards against
//! span-collision bugs: two HIR expressions sharing `span.start` must
//! carry distinct resolved types.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmtKind};

use super::analyze_code;
use crate::error::ErrorCode;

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

fn find_in_hir_stmt<'a, F>(stmt: &'a axle_hir::stmt::HirStmt, pred: &F) -> Option<&'a HirExpr>
where
    F: Fn(&HirExpr) -> bool,
{
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => v.init.as_ref().and_then(|e| find_in_hir_expr(e, pred)),
        HirStmtKind::Expression(e) => find_in_hir_expr(e, pred),
        HirStmtKind::Return(Some(e)) => find_in_hir_expr(e, pred),
        HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => find_in_hir_block(b, pred),
        HirStmtKind::If(i) => find_in_hir_expr(&i.condition, pred)
            .or_else(|| find_in_hir_block(&i.then_block, pred))
            .or_else(|| i.else_block().and_then(|b| find_in_hir_block(b, pred)))
            .or_else(|| i.else_if().and_then(|s| find_in_hir_stmt(s, pred))),
        // Loops, try/catch, throw, defer, synchronized — named one by one
        // because a `_` arm would drop their nested expressions silently, and
        // an invariant could then never reach an expression buried inside a
        // loop body / catch arm / `throw`.
        HirStmtKind::While(w) => {
            find_in_hir_expr(&w.condition, pred).or_else(|| find_in_hir_block(&w.body, pred))
        }
        HirStmtKind::DoWhile(dw) => {
            find_in_hir_block(&dw.body, pred).or_else(|| find_in_hir_expr(&dw.condition, pred))
        }
        HirStmtKind::ForLoop(fl) => fl
            .init
            .as_ref()
            .and_then(|s| find_in_hir_stmt(s, pred))
            .or_else(|| {
                fl.condition
                    .as_ref()
                    .and_then(|c| find_in_hir_expr(c, pred))
            })
            .or_else(|| fl.update.as_ref().and_then(|u| find_in_hir_expr(u, pred)))
            .or_else(|| find_in_hir_block(&fl.body, pred)),
        HirStmtKind::ForOf(fo) => {
            find_in_hir_expr(&fo.iterable, pred).or_else(|| find_in_hir_block(&fo.body, pred))
        }
        HirStmtKind::Throw(t) => find_in_hir_expr(&t.value, pred),
        HirStmtKind::TryCatch(tc) => find_in_hir_block(&tc.try_block, pred)
            .or_else(|| {
                tc.catches
                    .iter()
                    .find_map(|c| find_in_hir_block(&c.body, pred))
            })
            .or_else(|| {
                tc.finally_block
                    .as_ref()
                    .and_then(|b| find_in_hir_block(b, pred))
            }),
        HirStmtKind::Synchronized(s) => {
            find_in_hir_expr(&s.lock, pred).or_else(|| find_in_hir_block(&s.body, pred))
        }
        HirStmtKind::Defer(inner) => find_in_hir_stmt(inner, pred),
        HirStmtKind::Free(e) => find_in_hir_expr(e, pred),
        HirStmtKind::Return(None) => None,
        // The remaining statement kinds carry no source-level nested
        // expression a resolved-type invariant needs to reach: bare
        // `break` / `continue`, the compiler-synthesised cleanup forms
        // (drop / free-array / dtor / array fill-copy), `super(...)`,
        // nested items, and the `Error` placeholder. Listed under a
        // single `_` deliberately — these are the leaves of the search,
        // not a blind spot in the control-flow descent above.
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
        // Calls, casts, and the value-position control-flow shapes whose
        // nested expressions the previous `_` arm dropped — a resolved-type
        // invariant on a call argument / cast operand / ternary branch /
        // match arm could never be reached before this descent.
        HirExprKind::Call(c) => c.args.iter().find_map(|a| find_in_hir_expr(a, pred)),
        HirExprKind::Cast(c) => find_in_hir_expr(&c.expr, pred),
        HirExprKind::Ternary(t) => find_in_hir_expr(&t.cond, pred)
            .or_else(|| find_in_hir_expr(&t.then_expr, pred))
            .or_else(|| find_in_hir_expr(&t.else_expr, pred)),
        HirExprKind::Match(m) => find_in_hir_expr(&m.scrutinee, pred).or_else(|| {
            m.arms.iter().find_map(|arm| {
                arm.guard
                    .as_ref()
                    .and_then(|g| find_in_hir_expr(g, pred))
                    .or_else(|| find_in_hir_expr(&arm.body, pred))
            })
        }),
        HirExprKind::Await(a) => find_in_hir_expr(&a.future, pred),
        HirExprKind::Block(b) => find_in_hir_block(b, pred),
        // The remaining expression kinds are leaves (literals, `Local` /
        // `Param` / `SelfExpr`, scoped paths) or carry only non-searchable
        // payloads for these resolved-type invariants. Grouped under a
        // single `_` deliberately — the call / cast / control-flow descent
        // above closes the blind spots; this is the leaf set.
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
        "fn run(n : i32, s : string) : i32 { let x : i32 = n + 2; let y : string = \"a\" + s; \
         Console::println(y); return x; }",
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

/// The outer function's return-type must be restored
/// after a nested function has been analysed: the flat
/// `current_function_return_type: Option<AxleType>` is otherwise overwritten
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

/// G2: consuming an `own` parameter twice via two `own`
/// argument transfers must produce a flow-sensitive ownership
/// error (E0501 use-after-consume). Plain reads of an `own`
/// param do *not* count as consumes — the flow tracker only
/// transitions a binding to `Consumed` when it crosses an
/// `OwnershipKind::Owned` callee parameter (see
/// `flow::transfers::apply_call_consume`).
#[test]
fn test_owned_param_consumed_twice_rejected() {
    let result = analyze_code(
        "fn consume(own x : i32) : void { } \
         fn caller(own x : i32) : void { consume(x); consume(x); }",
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

/// T9: `mut` parameter never mutated → diagnostic.
#[test]
fn test_mut_param_never_mutated_rejected() {
    let result = analyze_code(
        "struct P { v : i32; }
fn f(mut p : P) : void { let a : i32 = p.v; }",
    );
    assert!(result.is_err(), "expected mut warning, got {:?}", result);
    let errs = result.unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.message.contains("declared `mut` but is never changed")),
        "expected the unused-`mut` diagnostic in {:?}",
        errs
    );
}

/// T9: `mut` parameter assigned to in the body is accepted.
#[test]
fn test_mut_param_mutated_ok() {
    let result = analyze_code(
        "struct P { v : i32; }
fn f(mut p : P) : void { p.v = 42; }",
    );
    assert!(result.is_ok(), "expected ok, got {:?}", result);
}

/// T5: non-void function with an if/else where only one branch
/// returns must be rejected (missing return on the other path).
#[test]
fn test_if_only_one_branch_returns_rejected() {
    let result = analyze_code("fn f(x : bool) : i32 { if (x) { return 1; } }");
    assert!(
        result.is_err(),
        "expected missing-return error, got {:?}",
        result
    );
    let errs = result.unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.message.contains("without a `return`")),
        "expected missing-return diagnostic in {:?}",
        errs
    );
}

/// T5: if/else where both branches return is accepted.
#[test]
fn test_if_else_both_branches_return_ok() {
    let result = analyze_code("fn f(x : bool) : i32 { if (x) { return 1; } else { return 2; } }");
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

/// G2: using an `own` parameter exactly once is fine.
#[test]
fn test_owned_param_used_once_ok() {
    let result = analyze_code("fn take(own x : i32) : void { var a : i32 = x; }");
    assert!(result.is_ok(), "expected ok, got {:?}", result);
}

#[test]
fn test_resolved_type_populated_on_identifier() {
    // The chain is seeded from a **parameter**, not a literal. This invariant is
    // about a local read carrying its resolved type; a literal-seeded fixture
    // (`let a = 7; let b = a;`) const-folds to `return 7` and leaves no local
    // read to inspect, so it would pass or fail on the folder's reach rather
    // than on type resolution. `b` is read by the return so DCE keeps both
    // decls alive.
    let tp = analyze_code("fn f(n : i32) : i32 { var a : i32 = n; var b : i32 = a; return b; }")
        .unwrap();
    // In HIR, reading a local is `HirExprKind::Local`. Find the one
    // referencing `a` (the read, not the decl).
    let id = find_hir_expr(&tp, &|e| matches!(e.kind, HirExprKind::Local(_)))
        .expect("local read not found in HIR");
    assert_eq!(id.ty, HirType::I32);
}

// ─── Memory subsystem invariants ───────────────────────────────────────────
//
// The asserts below pin the post-consolidation contract for the
// cleanup pass : every owning binding emits the matching release
// at every exit edge of its scope. A regression that silently
// removes the cleanup (e.g. a refactor of `drop_insertion`
// that misses the break / continue path) breaks one of these tests
// instead of leaking memory in production.

/// Count every `HirStmtKind` matching `pred` reachable from
/// `block`, recursing through every nested control-flow body.
fn count_stmts_matching<F>(block: &HirBlock, pred: &F) -> usize
where
    F: Fn(&axle_hir::stmt::HirStmt) -> bool,
{
    let mut n = 0;
    for s in &block.stmts {
        if pred(s) {
            n += 1;
        }
        match &s.kind {
            HirStmtKind::If(i) => {
                n += count_stmts_matching(&i.then_block, pred);
                if let Some(b) = i.else_block() {
                    n += count_stmts_matching(b, pred);
                }
                if let Some(ei) = i.else_if() {
                    let mut tmp = HirBlock::empty(s.span);
                    tmp.stmts.push(ei.clone());
                    n += count_stmts_matching(&tmp, pred);
                }
            }
            HirStmtKind::While(w) => n += count_stmts_matching(&w.body, pred),
            HirStmtKind::DoWhile(dw) => n += count_stmts_matching(&dw.body, pred),
            HirStmtKind::ForLoop(fl) => n += count_stmts_matching(&fl.body, pred),
            HirStmtKind::ForOf(fo) => n += count_stmts_matching(&fo.body, pred),
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => n += count_stmts_matching(b, pred),
            HirStmtKind::TryCatch(tc) => {
                n += count_stmts_matching(&tc.try_block, pred);
                for c in &tc.catches {
                    n += count_stmts_matching(&c.body, pred);
                }
                if let Some(fb) = &tc.finally_block {
                    n += count_stmts_matching(fb, pred);
                }
            }
            HirStmtKind::Synchronized(s2) => n += count_stmts_matching(&s2.body, pred),
            _ => {}
        }
    }
    n
}

fn is_refcount_dec_stmt(stmt: &axle_hir::stmt::HirStmt) -> bool {
    if let HirStmtKind::Expression(e) = &stmt.kind {
        return matches!(e.kind, HirExprKind::RefcountDec { .. });
    }
    false
}

fn is_refcount_inc_stmt(stmt: &axle_hir::stmt::HirStmt) -> bool {
    if let HirStmtKind::Expression(e) = &stmt.kind {
        return matches!(e.kind, HirExprKind::RefcountInc { .. });
    }
    false
}

#[test]
fn test_shared_binding_emits_refcount_dec_at_scope_exit() {
    // A `Shared<Cell>` local with no aliasing should land exactly
    // one `RefcountDec` (the scope-exit dec emitted by the cleanup
    // pass). Without it the strong count never drops, the
    // destructor never fires.
    let src = "
        class Cell { pub(file) value : i32 }
        fn use_shared() : void {
            var c : Shared<Cell> = share new Cell(7);
        }
    ";
    let tp = analyze_code(src).unwrap();
    let body = &tp
        .functions
        .iter()
        .find(|f| f.name == "use_shared")
        .expect("use_shared function present")
        .body;
    assert_eq!(
        count_stmts_matching(body, &is_refcount_dec_stmt),
        1,
        "exactly one RefcountDec expected at scope exit"
    );
}

#[test]
fn test_shared_alias_balances_inc_and_dec() {
    // `let q = p` on a `Shared<T>` binding must pair the
    // refcount_balance-emitted `RefcountInc` with the cleanup-
    // pass-emitted `RefcountDec` ; two decs without a matching inc
    // double-free the allocation.
    let src = "
        class Cell { pub(file) value : i32 }
        fn alias_shared() : void {
            var p : Shared<Cell> = share new Cell(1);
            var q : Shared<Cell> = p;
        }
    ";
    let tp = analyze_code(src).unwrap();
    let body = &tp
        .functions
        .iter()
        .find(|f| f.name == "alias_shared")
        .expect("alias_shared function present")
        .body;
    let inc_count = count_stmts_matching(body, &is_refcount_inc_stmt);
    let dec_count = count_stmts_matching(body, &is_refcount_dec_stmt);
    assert_eq!(
        inc_count, 1,
        "refcount_balance must insert one RefcountInc for the alias"
    );
    assert_eq!(
        dec_count, 2,
        "cleanup pass must dec both bindings at scope exit"
    );
}

#[test]
fn test_break_emits_cleanup_for_shared_binding() {
    // A `break` past a `Shared<T>` binding declared inside the
    // loop must emit a `RefcountDec` between the binding and the
    // break terminator. Without it the strong count leaks on every
    // iteration that exits via break.
    let src = "
        class Cell { pub(file) value : i32 }
        fn loop_break() : void {
            for (var i : i32 = 0; i < 10; i = i + 1) {
                var c : Shared<Cell> = share new Cell(i);
                if (i > 5) { break; }
            }
        }
    ";
    let tp = analyze_code(src).unwrap();
    let body = &tp
        .functions
        .iter()
        .find(|f| f.name == "loop_break")
        .expect("loop_break function present")
        .body;
    // At least one RefcountDec inside the loop body (the cleanup
    // pass emits one before the `break` terminator and one on the
    // fall-through path).
    let dec_count = count_stmts_matching(body, &is_refcount_dec_stmt);
    assert!(
        dec_count >= 1,
        "expected at least one RefcountDec inside the loop, got {dec_count}"
    );
}

#[test]
fn test_shared_self_assign_emits_inc_before_dec() {
    // A `Shared` rebind is balanced at the assignment site: the NEW
    // referent's `RefcountInc` must precede the OLD referent's
    // `RefcountDec` in statement order. On the degenerate rebind
    // `p = p;` (src == dst) a dec-first ordering would drop the strong
    // count to zero transiently — dtor + free mid-statement, then the
    // inc resurrects a dangling pointer. The pass-local ordering is
    // locked by `refcount_balance`'s unit tests; this invariant proves
    // the full pipeline (transforms + cleanup) preserves it end-to-end.
    let src = "
        class Cell { pub(file) value : i32 }
        fn self_assign() : i32 {
            var p : Shared<Cell> = share new Cell(1);
            p = p;
            return p.value;
        }
    ";
    let tp = analyze_code(src).unwrap();
    let body = &tp
        .functions
        .iter()
        .find(|f| f.name == "self_assign")
        .expect("self_assign function present")
        .body;
    let first_inc = body
        .stmts
        .iter()
        .position(is_refcount_inc_stmt)
        .expect("the Shared self-assign must emit a balancing RefcountInc");
    let first_dec = body
        .stmts
        .iter()
        .position(is_refcount_dec_stmt)
        .expect("the Shared rebind must emit a RefcountDec for the old referent");
    assert!(
        first_inc < first_dec,
        "the rebind's RefcountInc (stmt #{first_inc}) must precede the first \
         RefcountDec (stmt #{first_dec}) — dec-first frees the object \
         transiently on a self-assign"
    );
}

#[test]
fn test_throwing_call_with_live_owned_local_is_stamped_for_unwind() {
    // A throwing `Call` executed while an owned local is live must carry a
    // cleanup stamp on its **own** `CallEffect` — the field `drop_insertion`
    // fills as it walks the body. Codegen's post-call unwind edge re-runs those
    // cleanups when the call throws past a try-less frame; a missing stamp
    // silently leaks the owned buffer on every propagated exception.
    // 10000 `i32` slots: past what a frame slot may hold, so `buf` is a heap
    // block with a release rather than a slot the frame reclaims. The alias
    // names `buf` as a whole value: a buffer only indexed lives in the frame's
    // arena, which the frame reclaims too.
    let src = "
        fn boom() : i32 ! ArithmeticException {
            throw ArithmeticException(\"boom\");
        }
        fn holder() : void ! ArithmeticException {
            var buf : i32[] = new i32[10000];
            buf[0] = 7;
            let pinned : i32[] = buf;
            let v : i32 = boom();
            buf[1] = v;
        }
    ";
    let tp = analyze_code(src).unwrap();
    let holder = tp
        .functions
        .iter()
        .find(|f| f.name == "holder")
        .expect("holder function present");
    // The only `Call` in holder is `boom()` — `new T[n]` lowers to
    // `NewArray`, the index stores to plain assignments.
    let call = find_in_hir_block(&holder.body, &|e| matches!(e.kind, HirExprKind::Call(_)))
        .expect("holder must contain the boom() call");
    let HirExprKind::Call(c) = &call.kind else {
        panic!("the finder matched a Call, so the node is one");
    };
    let stamps = c.effect.unwind_cleanups();
    assert!(
        !stamps.is_empty(),
        "the throwing call must carry the live owned `buf`'s cleanup on its \
         own unwind edge — an unstamped call leaks the buffer on the unwind edge"
    );
}

#[test]
fn test_no_e0512_emitted_anywhere_in_sema() {
    // No sema factory mints E0512. The slot stays in `ErrorCode` so older
    // diagnostic snapshots still resolve.
    use std::collections::HashSet;
    let src = "
        class Cell { pub(file) value : i32 }
        fn make_shared_cell() : void {
            var c : Shared<Cell> = share new Cell(7);
        }
    ";
    let errs = analyze_code(src).unwrap_err_or_default();
    let codes: HashSet<ErrorCode> = errs.iter().map(|e| e.code).collect();
    assert!(
        !codes.contains(&ErrorCode::E0512),
        "E0512 must not be emitted ; got codes {:?}",
        codes
    );
}

/// Helper for the "no error expected, but if there is one we want
/// the diagnostic list to inspect" pattern. Diverges from
/// `unwrap` so the test prints the codes when it fails.
trait UnwrapErrOrDefault {
    fn unwrap_err_or_default(self) -> Vec<axle_sema::SemanticError>;
}

impl UnwrapErrOrDefault for axle_sema::SemanticResult<axle_hir::program::HirProgram> {
    fn unwrap_err_or_default(self) -> Vec<axle_sema::SemanticError> {
        match self {
            Ok(_) => Vec::new(),
            Err(errs) => errs,
        }
    }
}
