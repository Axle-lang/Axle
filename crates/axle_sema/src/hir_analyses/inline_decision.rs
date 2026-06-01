//! Stamp `HirFunction::inline_hint` for every function.
//!
//! The function-shape test is a sema-level decision ("codegen reads,
//! sema decides"): a function qualifies for `alwaysinline` iff its
//! body is a single `return <leaf-or-arith-tree>;`. Codegen reads the
//! stamp rather than inspecting the body.
//!
//! The accepted shapes — all "small wrapper" patterns whose inline
//! cost is trivially smaller than the `call` overhead they replace:
//!
//! 1. **Leaf return** — `return <arith-tree-of-literals-and-params>;`.
//!    Original shape; covers constants (`fn pi() { return 3.14; }`)
//!    and arithmetic one-liners (`fn maxF(a, b) { return a + b; }`).
//!
//! 2. **Thin wrapper** — `return <fn(args)>;` or
//!    `return <fn(args) as T>;` where every arg is a pure-arith leaf.
//!    Covers libm wrappers (`fn sin(x) { return __libm_sin(x); }`)
//!    and casting wrappers
//!    (`fn round(x) { return __libm_round(x) as i64; }`). Without
//!    this rule each transcendental call paid a thunk-call to the
//!    wrapper + a tail-call to libm; with it the call site jumps
//!    straight to libm.
//!
//! 3. **Branch-then-return** — `if (cond) { return X; } return Y;`
//!    where `cond`/X/Y are all pure-arith leaves. Covers
//!    `absI64` / `minI64` / `maxI64` / `signI64` and similar
//!    branchy primitives. LLVM's inliner cost model would refuse
//!    to inline an `External`-linkage function this size; the
//!    explicit `alwaysinline` overrides that.

use axle_common::limits::INLINE_HINT_STMT_THRESHOLD;
use axle_hir::stmt::HirIfStmt;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind, InlineHint,
};

/// Iterate every function and stamp `inline_hint`.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.inline_hint = decide(f);
    }
}

/// Per-function rule. Pulled out as `pub fn` so test fixtures that
/// build a `HirFunction` directly can reuse it without rebuilding
/// a `HirProgram`.
///
/// Three-tier decision:
///   - `Always`: the trivial-inline shapes documented in the
///     module header (single-return-leaf, thin wrapper, branch-then-
///     return).
///   - `Hint`: bodies with ≤ `INLINE_HINT_STMT_THRESHOLD` top-level
///     statements that don't qualify for `Always`, OR any function the
///     source marked `inline fn` (an explicit user request escalates to
///     at least `Hint`).
///   - `None`: anything larger.
pub(super) fn decide(f: &HirFunction) -> InlineHint {
    if f.is_native || f.is_async {
        return InlineHint::None;
    }
    if is_trivial(f) {
        return InlineHint::Always;
    }
    // A user `inline fn` escalates to at least `Hint` regardless of
    // body size; absent the keyword, the size heuristic decides.
    if f.is_inline || body_stmt_count(&f.body) <= INLINE_HINT_STMT_THRESHOLD {
        return InlineHint::Hint;
    }
    InlineHint::None
}

/// Approximate body size — top-level statements only. A nested
/// block counts as one statement; recursing inside would mis-
/// classify short outer bodies whose inner block is large. A
/// proper LLVM instruction-count cost model is the long-term
/// replacement. Moved verbatim from codegen.
fn body_stmt_count(body: &HirBlock) -> usize {
    body.stmts.len() + usize::from(body.result.is_some())
}

/// `true` iff the body matches one of the inline-friendly shapes
/// documented at the top of this file.
fn is_trivial(f: &HirFunction) -> bool {
    if let Some(expr) = single_return_expr(&f.body) {
        return is_inline_friendly_return(expr);
    }
    is_branch_return_shape(&f.body)
}

/// Predicate for the single-return body — accepts a pure-arith
/// leaf (original rule), a thin call wrapper, or a cast of either.
fn is_inline_friendly_return(expr: &HirExpr) -> bool {
    is_inline_friendly_return_depth(expr, 0)
}

/// A "trivial" body cannot reasonably nest more than a handful of
/// casts (sema's coercer collapses chains), but the recursion isn't
/// structurally bounded — depth-cap it so a pathological HIR (manual
/// HIR construction in tests, future passes synthesising long cast
/// chains) can't blow the stack.
const MAX_CAST_DEPTH: u8 = 8;

fn is_inline_friendly_return_depth(expr: &HirExpr, depth: u8) -> bool {
    if expr.is_pure_arith_leaf() {
        return true;
    }
    match &expr.kind {
        HirExprKind::Call(call) => call.args.iter().all(HirExpr::is_pure_arith_leaf),
        HirExprKind::Cast(cast) if depth < MAX_CAST_DEPTH => {
            is_inline_friendly_return_depth(&cast.expr, depth + 1)
        }
        _ => false,
    }
}

/// Predicate for the `if (cmp) { return X; } return Y;` shape.
/// Both branches must produce pure-arith-leaf returns; the
/// condition itself must be a pure-arith leaf so the inliner sees
/// no hidden side effects.
fn is_branch_return_shape(body: &HirBlock) -> bool {
    if body.result.is_some() || body.stmts.len() != 2 {
        return false;
    }
    let HirStmtKind::If(if_node) = &body.stmts[0].kind else {
        return false;
    };
    if !is_simple_then_return_if(if_node) {
        return false;
    }
    let HirStmtKind::Return(Some(tail)) = &body.stmts[1].kind else {
        return false;
    };
    tail.is_pure_arith_leaf()
}

/// Predicate for the `if (leaf-cmp) { return <leaf>; }` half of the
/// branch-then-return shape. Rejects `else` / `else if` chains and
/// any non-leaf condition or return body — the inliner only fires
/// on the absI64-style match where the cost is two LLVM IR
/// instructions plus a conditional branch.
fn is_simple_then_return_if(if_node: &HirIfStmt) -> bool {
    if if_node.else_if.is_some() {
        return false;
    }
    if let Some(else_block) = &if_node.else_block {
        if !else_block.stmts.is_empty() || else_block.result.is_some() {
            return false;
        }
    }
    if !if_node.condition.is_pure_arith_leaf() {
        return false;
    }
    then_branch_is_leaf_return(&if_node.then_block)
}

/// `true` iff `then_branch` is a single `return <leaf>;` statement.
/// Matches the `absI64` / `minI64` shape exactly — anything else
/// (compound body, nested if, statement-then-return, …) falls
/// through to the standard inliner cost model.
fn then_branch_is_leaf_return(then_block: &HirBlock) -> bool {
    if then_block.stmts.len() != 1 || then_block.result.is_some() {
        return false;
    }
    let HirStmtKind::Return(Some(expr)) = &then_block.stmts[0].kind else {
        return false;
    };
    expr.is_pure_arith_leaf()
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;

    /// A body with more statements than `INLINE_HINT_STMT_THRESHOLD`, so
    /// the size heuristic alone yields `None` (isolating the `is_inline`
    /// escalation).
    fn large_body() -> HirBlock {
        let stmts = (0..(INLINE_HINT_STMT_THRESHOLD + 3))
            .map(|_| HirStmt::new(HirStmtKind::Break, Span::dummy()))
            .collect();
        HirBlock::new(stmts, Span::dummy())
    }

    #[test]
    fn test_decide_inline_keyword_escalates_large_body_to_hint() {
        let f = HirFunction {
            body: large_body(),
            is_inline: true,
            ..Default::default()
        };
        assert_eq!(decide(&f), InlineHint::Hint);
    }

    #[test]
    fn test_decide_large_body_without_inline_is_none() {
        let f = HirFunction {
            body: large_body(),
            ..Default::default()
        };
        assert_eq!(decide(&f), InlineHint::None);
    }

    #[test]
    fn test_decide_native_inline_stays_none() {
        let f = HirFunction {
            body: large_body(),
            is_inline: true,
            is_native: true,
            ..Default::default()
        };
        assert_eq!(decide(&f), InlineHint::None);
    }
}
