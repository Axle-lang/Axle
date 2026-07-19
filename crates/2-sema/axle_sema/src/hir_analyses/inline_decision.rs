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
//!    Covers libm wrappers (`fn sin(x) { return libm::sin(x); }`)
//!    and casting wrappers
//!    (`fn round(x) { return libm::round(x) as i64; }`). Without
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
//!
//! 4. **Small non-recursive body** — any function whose recursive
//!    statement count is ≤ [`INLINE_ALWAYS_STMT_THRESHOLD`], that is not
//!    on a direct-call cycle ([`super::call_graph`]), does not use an
//!    arena, and is neither native nor async. This is the `-O0` lever:
//!    the only inliner that runs at `-O0` is the `always-inline` pass, so
//!    a hot leaf helper with a loop (which shapes 1–3 never match) is
//!    folded only if stamped `Always` here. Excludes cycle members
//!    (`alwaysinline` on a recursive function is an LLVM hard error) and
//!    `uses_arena` functions (inlining would merge the callee's arena
//!    scope into the caller and could defeat its per-call reset).

use crate::hir_analyses::call_graph;
use axle_common::limits::{INLINE_ALWAYS_STMT_THRESHOLD, INLINE_HINT_STMT_THRESHOLD};
use axle_hir::stmt::HirIfStmt;
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt,
    HirStmtKind, InlineHint,
};
use std::collections::HashSet;

/// Build the direct-call cycle set once, then stamp `inline_hint` for
/// every function against it.
pub(crate) fn run(program: &mut HirProgram) {
    let recursive = call_graph::recursive_functions(program);
    for f in program.functions.iter_mut() {
        f.inline_hint = decide(f, &recursive);
    }
}

/// Per-function rule. `recursive` is the set of functions on a
/// direct-call cycle ([`super::call_graph`]); a member of it can never be
/// `Always` (LLVM rejects `alwaysinline` on a recursive function). Passed
/// in (rather than recomputed per function) so `run` builds it once, and
/// so test fixtures can drive the cycle case with an explicit set.
///
/// Four-tier decision:
///   - `Always`: the trivial-inline shapes 1–3 in the module header,
///     OR shape 4 (small non-recursive non-arena body) — all gated on
///     the function not being on a call cycle.
///   - `Hint`: bodies with ≤ `INLINE_HINT_STMT_THRESHOLD` top-level
///     statements that don't qualify for `Always`, OR any function the
///     source marked `inline fn` (an explicit user request escalates to
///     at least `Hint`).
///   - `None`: anything larger.
pub(super) fn decide(f: &HirFunction, recursive: &HashSet<FunctionId>) -> InlineHint {
    if f.is_native || f.is_async {
        return InlineHint::None;
    }
    let on_cycle = recursive.contains(&f.id);
    // Shapes 1–3 (trivial one-liners) and shape 4 (small body) both
    // demand the function is not on a call cycle.
    if !on_cycle
        && (is_trivial(f, f.id)
            || (!f.uses_arena && body_size(&f.body) <= INLINE_ALWAYS_STMT_THRESHOLD))
    {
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
/// classify short outer bodies whose inner block is large. Drives the
/// softer `Hint` tier only.
fn body_stmt_count(body: &HirBlock) -> usize {
    body.stmts.len() + usize::from(body.result.is_some())
}

/// Recursive statement count — statements at every nesting depth (a loop
/// body, `if` arms, nested blocks all count). This is the real size proxy
/// for the `Always` shape-4 budget: a body with few top-level statements
/// but a large nested loop must NOT be judged small. Rides `HirVisit` so a
/// new `HirStmtKind` is counted automatically (CONV-028).
fn body_size(body: &HirBlock) -> usize {
    let mut counter = StmtCounter { count: 0 };
    walk_hir_block(&mut counter, body);
    counter.count
}

/// Counts every statement in a body at any depth.
struct StmtCounter {
    count: usize,
}

impl HirVisit for StmtCounter {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.count += 1;
        walk_hir_stmt(self, stmt);
    }
}

/// `true` iff the body matches one of the inline-friendly shapes
/// documented at the top of this file. `self_id` is the owning
/// function's id, threaded so a direct self-recursive thin wrapper
/// (`return self(args);`) is excluded — `alwaysinline` on a function
/// that calls itself is an LLVM hard error ("alwaysinline could not be
/// inlined"), and the recursion is legal source.
fn is_trivial(f: &HirFunction, self_id: FunctionId) -> bool {
    if let Some(expr) = single_return_expr(&f.body) {
        return is_inline_friendly_return(expr, self_id);
    }
    // The branch-then-return shape only admits pure-arith-leaf
    // conditions and returns (no `Call`), so it can never be a
    // self-recursive call — no `self_id` guard needed there.
    is_branch_return_shape(&f.body)
}

/// Predicate for the single-return body — accepts a pure-arith
/// leaf (original rule), a thin call wrapper, or a cast of either.
/// A call to `self_id` (direct self-recursion) is rejected.
fn is_inline_friendly_return(expr: &HirExpr, self_id: FunctionId) -> bool {
    is_inline_friendly_return_depth(expr, self_id, 0)
}

/// A "trivial" body cannot reasonably nest more than a handful of
/// casts (sema's coercer collapses chains), but the recursion isn't
/// structurally bounded — depth-cap it so a pathological HIR (manual
/// HIR construction in tests, future passes synthesising long cast
/// chains) can't blow the stack.
const MAX_CAST_DEPTH: u8 = 8;

fn is_inline_friendly_return_depth(expr: &HirExpr, self_id: FunctionId, depth: u8) -> bool {
    if expr.is_pure_arith_leaf() {
        return true;
    }
    match &expr.kind {
        // A thin wrapper qualifies only when it forwards to *another*
        // function: `return self(args);` is direct self-recursion, and
        // `alwaysinline` on a self-recursive function is rejected by LLVM.
        HirExprKind::Call(call) => {
            !matches!(&call.target, HirCallTarget::Function(fid) if *fid == self_id)
                && call.args.iter().all(HirExpr::is_pure_arith_leaf)
        }
        HirExprKind::Cast(cast) if depth < MAX_CAST_DEPTH => {
            is_inline_friendly_return_depth(&cast.expr, self_id, depth + 1)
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
    if if_node.else_if().is_some() {
        return false;
    }
    if let Some(else_block) = if_node.else_block() {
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

    /// A body larger than `INLINE_ALWAYS_STMT_THRESHOLD`, so shape 4
    /// (small-body `Always`) cannot fire and the softer tiers alone
    /// decide — isolating the `is_inline` escalation and the `None`
    /// fallback.
    fn large_body() -> HirBlock {
        let stmts = (0..(INLINE_ALWAYS_STMT_THRESHOLD + 3))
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
        assert_eq!(decide(&f, &HashSet::new()), InlineHint::Hint);
    }

    #[test]
    fn test_decide_large_body_without_inline_is_none() {
        let f = HirFunction {
            body: large_body(),
            ..Default::default()
        };
        assert_eq!(decide(&f, &HashSet::new()), InlineHint::None);
    }

    #[test]
    fn test_decide_native_inline_stays_none() {
        let f = HirFunction {
            body: large_body(),
            is_inline: true,
            is_native: true,
            ..Default::default()
        };
        assert_eq!(decide(&f, &HashSet::new()), InlineHint::None);
    }

    /// Shape 4: a small non-recursive, non-arena body with a loop (which
    /// shapes 1–3 never match) is stamped `Always` — the `-O0` lever.
    #[test]
    fn test_decide_small_loop_body_is_always() {
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Break, Span::dummy()),
                HirStmt::new(HirStmtKind::Break, Span::dummy()),
            ],
            Span::dummy(),
        );
        let f = HirFunction {
            body,
            ..Default::default()
        };
        assert_eq!(decide(&f, &HashSet::new()), InlineHint::Always);
    }

    /// The same small body, but the function sits on a call cycle: it must
    /// NOT be `Always` (LLVM rejects `alwaysinline` on a recursive fn).
    #[test]
    fn test_decide_small_body_on_cycle_is_not_always() {
        let id = FunctionId::new(3);
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            id,
            body,
            ..Default::default()
        };
        let recursive = HashSet::from([id]);
        assert_eq!(decide(&f, &recursive), InlineHint::Hint);
    }

    /// A small `uses_arena` body is excluded from shape-4 `Always`
    /// (inlining could merge its arena scope and defeat the per-call
    /// reset) — it falls back to the size-based `Hint`.
    #[test]
    fn test_decide_small_arena_body_is_not_always() {
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            body,
            uses_arena: true,
            ..Default::default()
        };
        assert_eq!(decide(&f, &HashSet::new()), InlineHint::Hint);
    }

    /// `return f(arg);` where `f` is the function itself (direct
    /// self-recursion) must NOT be stamped `Always` — `alwaysinline`
    /// on a self-recursive function is an LLVM hard error. The body is
    /// small, so it falls back to `Hint`, not `Always`.
    #[test]
    fn test_decide_direct_self_recursive_wrapper_is_not_always() {
        use axle_hir::{HirCallExpr, HirExpr, HirExprKind, HirNodeId, HirType};

        let self_id = axle_hir::FunctionId::new(7);
        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(1),
        );
        let recursive_call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(self_id),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(recursive_call)),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let f = HirFunction {
            id: self_id,
            body,
            return_type: HirType::I64,
            ..Default::default()
        };
        // The call graph places a direct self-recursive function on a
        // cycle; the cycle set (not the shape check) is what forbids
        // `Always` and keeps it at the size-based `Hint`.
        let recursive = HashSet::from([self_id]);
        assert_eq!(decide(&f, &recursive), InlineHint::Hint);
    }

    /// The same thin-wrapper shape forwarding to a *different* function
    /// stays `Always` — only self-recursion is excluded.
    #[test]
    fn test_decide_thin_wrapper_to_other_fn_stays_always() {
        use axle_hir::{HirCallExpr, HirExpr, HirExprKind, HirNodeId, HirType};

        let self_id = axle_hir::FunctionId::new(7);
        let other = axle_hir::FunctionId::new(8);
        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(1),
        );
        let call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(other),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
            Span::dummy(),
        );
        let f = HirFunction {
            id: self_id,
            body,
            return_type: HirType::I64,
            ..Default::default()
        };
        assert_eq!(decide(&f, &HashSet::new()), InlineHint::Always);
    }
}
