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

use axle_hir::{HirBlock, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind};
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Public entry point used by `functions::declare`. No-op when the
/// function isn't trivial.
pub(super) fn apply_if_trivial<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if !is_trivial(f) {
        return;
    }
    add_function_enum_attribute(context, llvm_fn, "alwaysinline");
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
        Some(expr) => is_trivial_leaf(expr),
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

/// `true` iff `expr` is a side-effect-free arithmetic / read tree
/// over locals, params, literals, and `this`. Function calls,
/// allocations, branches, and complex builder shapes all return
/// `false`. The set here mirrors what `apply_arith_op` lowers to a
/// short instruction sequence — anything else is big enough that
/// LLVM's inliner heuristic should handle it.
fn is_trivial_leaf(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::This => true,
        HirExprKind::Unary(u) => is_trivial_leaf(&u.operand),
        HirExprKind::ArithBinary(ab) => is_trivial_leaf(&ab.lhs) && is_trivial_leaf(&ab.rhs),
        HirExprKind::CmpBinary(cb) => is_trivial_leaf(&cb.lhs) && is_trivial_leaf(&cb.rhs),
        HirExprKind::BitBinary(bb) => is_trivial_leaf(&bb.lhs) && is_trivial_leaf(&bb.rhs),
        _ => false,
    }
}

/// Attach a Rust-name LLVM enum attribute to a function. Centralised
/// here because every site that calls inkwell's attribute API needs
/// the same `get_named_enum_kind_id` lookup; if it ever fails we
/// silently skip the hint rather than fail codegen — the function
/// stays valid, just non-inlined.
fn add_function_enum_attribute(context: &Context, llvm_fn: FunctionValue<'_>, name: &str) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}
