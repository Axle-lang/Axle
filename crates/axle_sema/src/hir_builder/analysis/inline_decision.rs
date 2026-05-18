//! Stamp `HirFunction::inline_hint` for every function.
//!
//! The rule was previously open-coded in
//! `axle_codegen::hir_codegen::optimization::inline_hint::is_trivial`:
//! a function qualifies for `alwaysinline` iff its body is a single
//! `return <leaf-or-arith-tree>;`. The function-shape test is a
//! sema-level decision; codegen should just read the stamp.
//!
//! "codegen reads, sema decides".

use axle_hir::{HirBlock, HirExpr, HirFunction, HirProgram, HirStmt, HirStmtKind, InlineHint};

/// Iterate every function and stamp `inline_hint`.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.inline_hint = decide(f);
    }
}

/// Per-function rule. Pulled out as `pub fn` so test fixtures that
/// build a `HirFunction` directly can reuse it without rebuilding
/// a `HirProgram`.
pub(super) fn decide(f: &HirFunction) -> InlineHint {
    if is_trivial(f) {
        InlineHint::Always
    } else {
        InlineHint::None
    }
}

/// `true` iff the body is a single `return <leaf-or-arith-tree>;`.
fn is_trivial(f: &HirFunction) -> bool {
    match single_return_expr(&f.body) {
        Some(expr) => expr.is_pure_arith_leaf(),
        None => false,
    }
}

fn single_return_expr(body: &HirBlock) -> Option<&HirExpr> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    match &body.stmts[0] {
        HirStmt {
            kind: HirStmtKind::Return(Some(expr)),
            ..
        } => Some(expr),
        _ => None,
    }
}
