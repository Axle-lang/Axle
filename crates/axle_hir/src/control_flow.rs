//! Structural control-flow queries over the HIR.
//!
//! Pure, side-effect-free recursion over `HirBlock` / `HirStmt` — no
//! types, no naming, no allocation. Shared so the two consumers cannot
//! drift:
//!
//! - `axle_sema::hir_checks::flow::reachable_return` (E0009 missing
//!   return) calls [`block_terminates`] with `tail_is_exit = true`: a
//!   block's tail expression is the function's implicit return value, so
//!   it counts as termination.
//! - `axle_sema::hir_passes::drop_insertion` calls [`stmt_terminates`]
//!   with `tail_is_exit = false`: there a tail expression is a
//!   fall-through *value* the dec-hoist still has to run before, so it is
//!   **not** an exit; only a `return` / `throw` / divergent infinite loop
//!   means control never reaches the scope-exit dec append point.
//!
//! `break` / `continue` are intentionally **not** treated as termination
//! here: they leave the enclosing loop, not the function. A caller that
//! needs "leaves the current block" (drop-insertion's per-block dec gate)
//! ORs a bare-`break`/`continue` check on top of [`stmt_terminates`].

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

/// `true` when every path through `block` leaves the function via
/// `return` / `throw` (or a divergent infinite loop). When `tail_is_exit`
/// the block's tail expression (`block.result`) counts as an implicit
/// return; otherwise it is a fall-through value (see the module doc).
pub fn block_terminates(block: &HirBlock, tail_is_exit: bool) -> bool {
    let tail = tail_is_exit && block.result.is_some();
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return tail;
    }
    // Any top-level return / throw guarantees the block exits there.
    // Nested returns (inside `if` arms etc.) are handled recursively via
    // `stmt_terminates` on the last statement.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)))
    {
        return true;
    }
    stmts
        .last()
        .is_some_and(|s| stmt_terminates(s, tail_is_exit))
        || tail
}

/// `true` when `stmt`'s every path leaves the function via `return` /
/// `throw` (or a divergent infinite loop). `tail_is_exit` is threaded
/// into nested blocks (see [`block_terminates`]).
pub fn stmt_terminates(stmt: &HirStmt, tail_is_exit: bool) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Block(b) => block_terminates(b, tail_is_exit),
        HirStmtKind::If(i) => {
            let then_ok = block_terminates(&i.then_block, tail_is_exit);
            let else_ok = match (&i.else_block, &i.else_if) {
                (Some(b), _) => block_terminates(b, tail_is_exit),
                (None, Some(ei)) => stmt_terminates(ei, tail_is_exit),
                (None, None) => false,
            };
            then_ok && else_ok
        }
        // `try { … } catch { … } finally { … }` terminates when the
        // try-block AND every catch arm terminate, or when a `finally`
        // that itself terminates runs last on every path.
        HirStmtKind::TryCatch(tc) => {
            tc.finally_block
                .as_ref()
                .is_some_and(|b| block_terminates(b, tail_is_exit))
                || (block_terminates(&tc.try_block, tail_is_exit)
                    && tc
                        .catches
                        .iter()
                        .all(|c| block_terminates(&c.body, tail_is_exit)))
        }
        // Transparent wrappers: terminate iff their body does.
        HirStmtKind::TryResources(tr) => block_terminates(&tr.body, tail_is_exit),
        HirStmtKind::Synchronized(s) => block_terminates(&s.body, tail_is_exit),
        // `while (true) { … }` / `do { … } while (true)` / C-style
        // `for (init; ; update)` with no break reachable from the body's
        // top level never falls through — divergence, not fall-through.
        HirStmtKind::While(w) => {
            matches!(w.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&w.body)
        }
        HirStmtKind::DoWhile(dw) => {
            matches!(dw.condition.kind, HirExprKind::BoolLiteral(true)) && !body_can_break(&dw.body)
        }
        HirStmtKind::ForLoop(fl) => fl.condition.is_none() && !body_can_break(&fl.body),
        // None of these leave the function on their own. A loop with a
        // normal exit condition can fall through (`ForOf` / `ForIn` and a
        // conditional `While` / `ForLoop`), and `Break` / `Continue` leave
        // the loop, not the function. Enumerated explicitly (no wildcard)
        // so a new `HirStmtKind` forces a decision here.
        HirStmtKind::Expression(_)
        | HirStmtKind::VariableDecl(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForIn(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// `true` when `block` contains a `break` that targets the enclosing loop
/// (a nested loop swallows its own `break`). Drives the infinite-loop
/// divergence arms of [`stmt_terminates`].
fn body_can_break(block: &HirBlock) -> bool {
    block.stmts.iter().any(stmt_can_break)
}

fn stmt_can_break(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Break => true,
        HirStmtKind::Block(b) => body_can_break(b),
        HirStmtKind::If(i) => {
            body_can_break(&i.then_block)
                || i.else_block.as_ref().is_some_and(body_can_break)
                || i.else_if.as_deref().is_some_and(stmt_can_break)
        }
        HirStmtKind::TryCatch(tc) => {
            body_can_break(&tc.try_block)
                || tc.catches.iter().any(|c| body_can_break(&c.body))
                || tc.finally_block.as_ref().is_some_and(body_can_break)
        }
        HirStmtKind::TryResources(tr) => body_can_break(&tr.body),
        HirStmtKind::Synchronized(s) => body_can_break(&s.body),
        HirStmtKind::Defer(inner) => stmt_can_break(inner),
        // Statement-position expressions can carry a control-flow shape
        // whose own statements include a `Break` (`let _ = { break; 0 };`).
        HirStmtKind::Expression(e) => expr_can_break(e),
        HirStmtKind::Return(Some(e)) => expr_can_break(e),
        HirStmtKind::VariableDecl(v) => v.init.as_ref().is_some_and(expr_can_break),
        // Nested loops swallow their own `break`.
        HirStmtKind::While(_)
        | HirStmtKind::DoWhile(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::ForOf(_)
        | HirStmtKind::ForIn(_) => false,
        // Cannot reach a `break` that targets this loop. Enumerated
        // explicitly (no wildcard) so a new `HirStmtKind` forces a
        // decision here.
        HirStmtKind::Return(None)
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Unset(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// `true` when `expr` carries a control-flow shape (`Block` / `if` /
/// `match` / ternary) whose nested statements contain a `break` reachable
/// at the enclosing loop's nesting level.
fn expr_can_break(expr: &HirExpr) -> bool {
    // Only the four control-flow-carrying expression kinds can hold a
    // statement-level `break`; every other `HirExprKind` (arithmetic,
    // call, literal, …) categorically cannot, so the wildcard is sound
    // here (a predicate, not a codegen dispatcher).
    #[allow(clippy::wildcard_enum_match_arm)]
    match &expr.kind {
        HirExprKind::Block(b) => body_can_break(b),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            expr_can_break(&c.then_expr) || expr_can_break(&c.else_expr)
        }
        HirExprKind::Match(m) => m
            .arms
            .iter()
            .any(|a| expr_can_break(&a.body) || a.guard.as_ref().is_some_and(expr_can_break)),
        _ => false,
    }
}
