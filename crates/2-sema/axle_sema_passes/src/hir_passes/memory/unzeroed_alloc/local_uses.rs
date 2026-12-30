//! What a statement or a body does to the fill loop an unzeroed buffer rests on:
//! whether it can leave before the fill has run, and whether it moves a binding
//! the fill counts with.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, RootBinding, WriteReach};
use axle_hir::query::Probe;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

/// `break` / `continue` / `return` / `throw`. One that targets a loop nested in
/// the body is harmless and counts too: it keeps the zero-fill, which is always
/// sound.
fn diverts(stmt: &HirStmt) -> Probe {
    Probe::found_when(matches!(
        stmt.kind,
        HirStmtKind::Break | HirStmtKind::Continue | HirStmtKind::Return(_) | HirStmtKind::Throw(_)
    ))
}

/// `true` when `block`'s statements can divert control away from a
/// per-iteration store. The exhaustive-fill proof requires the canonical store to
/// run on every iteration, so any diversion keeps the zero-fill.
pub(super) fn block_can_divert(block: &HirBlock) -> bool {
    block.any_stmt(diverts)
}

/// `true` when `stmt` can leave the enclosing block. Used while scanning
/// forward from a buffer's declaration to its fill loop: a statement that
/// may `return` / `throw` before the fill runs would leave the buffer's
/// elements raw.
pub(super) fn stmt_can_divert(stmt: &HirStmt) -> bool {
    stmt.any_stmt(diverts)
}

/// Whether `expr` itself writes `binding` or takes its address. A plain read (the
/// canonical `arr[idx]` read of the induction variable) does not.
fn mutates(expr: &HirExpr, binding: RootBinding) -> bool {
    let written = expr
        .kind
        .write()
        .and_then(|write| write.binding(WriteReach::Rooted));
    written == Some(binding)
}

/// `true` when any statement in `stmts` mutates `local` (assigns to it,
/// compound-assigns, increments/decrements, or takes its address). Used
/// to reject a fill loop whose induction variable is rewritten inside
/// the body: with the index mutated, the `0..N` range cannot prove each
/// index is visited exactly once, so the zero-fill must be retained.
pub(super) fn stmts_mutate_binding(stmts: &[HirStmt], binding: RootBinding) -> bool {
    stmts
        .iter()
        .any(|stmt| stmt.any_expr(|e| Probe::found_when(mutates(e, binding))))
}

/// `true` when `block` mutates `binding` in a statement or in its tail value,
/// which lives outside `block.stmts`.
pub(super) fn block_mutates_binding(block: &HirBlock, binding: RootBinding) -> bool {
    let in_tail = match &block.result {
        Some(tail) => expr_mutates_binding(tail, binding),
        None => false,
    };
    stmts_mutate_binding(&block.stmts, binding) || in_tail
}

/// `true` when every iteration runs the whole of `body` once with `induction`
/// holding the value its range gave it: nothing leaves early and nothing writes
/// the induction, in a statement or in the tail value.
///
/// A skipped store or a rewritten index stops the range from proving that each
/// index is visited exactly once.
pub(super) fn block_runs_every_iteration_unchanged(body: &HirBlock, induction: LocalId) -> bool {
    !block_can_divert(body) && !block_mutates_binding(body, RootBinding::Local(induction))
}

/// `true` when `expr` mutates `local` — the expression-level sibling of
/// [`stmts_mutate_binding`], for a block's tail `result` value (which lives
/// outside `body.stmts`). A for-of body whose tail expression rewrites the
/// induction index (`idx = …` / `idx++` / `&idx`) breaks the same
/// exhaustive-cover proof `stmts_mutate_binding` guards, so it must reject
/// the elision just as a statement-position mutation does.
pub(super) fn expr_mutates_binding(expr: &HirExpr, binding: RootBinding) -> bool {
    expr.any_expr(|e| Probe::found_when(mutates(e, binding)))
}
