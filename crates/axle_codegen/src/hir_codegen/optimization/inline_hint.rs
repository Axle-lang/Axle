//! `alwaysinline` LLVM attribute on trivial HIR functions.
//!
//! At -O0 LLVM's inliner is disabled, so even one-line helpers
//! (`fn add(a, b) : i32 { return a + b; }`) round-trip through a
//! call instruction. Tagging trivial functions with `alwaysinline`
//! makes the inliner run on them regardless of the opt level —
//! micro-benchmarks and step-through debuggers stop seeing dozens
//! of trampoline frames for what should be a single `add`.
//!
//! "Trivial" is intentionally narrow: we only want hints that are
//! correct *by construction* so a bug in the heuristic can't
//! generate ill-formed IR. The only shape we accept today is
//! `fn f(...) : T { return <leaf-or-arith-tree>; }` — see
//! [`is_trivial`].

use super::super::ctx::attr;
use axle_hir::{HirBlock, HirExpr, HirFunction, HirStmt, HirStmtKind};
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Public entry point used by `functions::declare`. No-op when the
/// function isn't trivial.
pub(in crate::hir_codegen) fn apply_if_trivial<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if !is_trivial(f) {
        return;
    }
    attr::api::add_fn_enum(context, llvm_fn, attr::names::FN_ALWAYSINLINE);
}

/// `true` iff the body is a single `return <leaf>;`.
///
/// Functions that return `Unit`, contain control flow, allocate, or
/// call other functions are intentionally excluded — the goal is to
/// inline pure micro-helpers, not to nudge the inliner on bigger
/// bodies (LLVM's cost model handles those once the opt pipeline
/// kicks in).
fn is_trivial(f: &HirFunction) -> bool {
    let body = &f.body;
    match single_return_expr(body) {
        Some(expr) => expr.is_pure_arith_leaf(),
        None => false,
    }
}

/// Extract the lone `return <expr>;` payload of a single-statement
/// body. Returns `None` for any other shape — empty bodies,
/// multi-statement bodies, bare `return;`, or bodies with a tail
/// expression (the `result` slot).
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
