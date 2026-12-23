//! The descent that reaches every loop a per-iteration rewind can bracket.
//!
//! Role: hold the set of locals visible at each statement, and hand each loop
//! payload that set, then the declarations of its body. One descent serves the
//! pass that stamps the rewind and the escape pass that bumps a buffer under it,
//! so the two meet the same loops with the same outer locals: a loop only one of
//! them reached would hold a buffer its rewind never reclaims.
//!
//! The descent follows statements only — through blocks, `if`, `try` and
//! `synchronized` — and never enters an expression, so a loop inside a
//! closure, an `async` block or a block-valued expression is reached by
//! neither reader and keeps no per-iteration scope.
//!
//! Entry invariant: the caller passes the locals declared outside the block.
//! Exit invariant: every reached loop was entered once and left once, in tree
//! order, and every declaration reached was handed to the innermost loop open.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{
    HirBlock, HirElse, HirForPattern, HirLoopMeta, HirStmt, HirStmtKind, HirVariableDecl,
};

/// What a reader of the iteration scopes does at each one.
pub(crate) trait IterationScopes {
    /// A loop whose body codegen brackets when its `meta` says so; `outer`
    /// holds the locals declared outside that body. Called before the body is
    /// descended.
    fn enter_loop(&mut self, meta: &mut HirLoopMeta, body: &HirBlock, outer: &HashSet<LocalId>);

    /// The loop entered last is left.
    fn leave_loop(&mut self) {}

    /// A declaration statement of the innermost loop entered, or of the block
    /// the descent started from when none is.
    fn declare(&mut self, _decl: &mut HirVariableDecl) {}
}

/// Descend `block`, whose outer locals are `outer`, handing each loop and
/// declaration to `scopes`.
pub(crate) fn walk_iteration_scopes(
    block: &mut HirBlock,
    outer: &HashSet<LocalId>,
    scopes: &mut impl IterationScopes,
) {
    let mut visible = outer.clone();
    for stmt in block.stmts.iter_mut() {
        walk_stmt(stmt, &mut visible, scopes);
    }
}

fn walk_stmt(
    stmt: &mut HirStmt,
    visible: &mut HashSet<LocalId>,
    scopes: &mut impl IterationScopes,
) {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(decl) => {
            visible.insert(decl.local);
            scopes.declare(decl);
        }
        HirStmtKind::While(w) => walk_loop(&mut w.meta, &mut w.body, visible, scopes),
        HirStmtKind::DoWhile(dw) => walk_loop(&mut dw.meta, &mut dw.body, visible, scopes),
        HirStmtKind::ForLoop(fl) => {
            // The `for` init statement shares scope with the body
            // (see `stmt::loops::for_loop`). Locals declared in
            // init are outer to the body, so seed them before the
            // body is read.
            let mut body_outer = visible.clone();
            if let Some(init) = &fl.init {
                collect_decl_locals_in_stmt(init, &mut body_outer);
            }
            walk_loop(&mut fl.meta, &mut fl.body, &body_outer, scopes);
        }
        HirStmtKind::ForOf(fo) => {
            // The induction binding is bound once per iteration outside
            // the body, so it is outer to it — same treatment as a
            // `for` loop's init declarations.
            let mut body_outer = visible.clone();
            collect_for_pattern_locals(&fo.pattern, &mut body_outer);
            walk_loop(&mut fo.meta, &mut fo.body, &body_outer, scopes);
        }
        HirStmtKind::If(i) => {
            walk_iteration_scopes(&mut i.then_block, visible, scopes);
            match &mut i.else_arm {
                Some(HirElse::Block(b)) => walk_iteration_scopes(b, visible, scopes),
                Some(HirElse::ElseIf(else_if)) => walk_stmt(else_if, visible, scopes),
                None => {}
            }
        }
        HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => {
            walk_iteration_scopes(b, visible, scopes)
        }
        HirStmtKind::TryCatch(tc) => {
            walk_iteration_scopes(&mut tc.try_block, visible, scopes);
            for c in tc.catches.iter_mut() {
                walk_iteration_scopes(&mut c.body, visible, scopes);
            }
            if let Some(fb) = tc.finally_block.as_mut() {
                walk_iteration_scopes(fb, visible, scopes);
            }
        }
        HirStmtKind::Synchronized(s) => walk_iteration_scopes(&mut s.body, visible, scopes),
        // No loop payload or declaration here, or a sub-tree this descent does
        // not enter. Enumerated explicitly (no wildcard) so a new loop-bearing
        // `HirStmtKind` forces a decision here.
        HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

/// Enter one loop, descend its body with `outer` as the body's outer locals,
/// and leave it.
fn walk_loop(
    meta: &mut HirLoopMeta,
    body: &mut HirBlock,
    outer: &HashSet<LocalId>,
    scopes: &mut impl IterationScopes,
) {
    scopes.enter_loop(meta, body, outer);
    walk_iteration_scopes(body, outer, scopes);
    scopes.leave_loop();
}

fn collect_decl_locals_in_stmt(stmt: &HirStmt, out: &mut HashSet<LocalId>) {
    if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
        out.insert(decl.local);
    }
}

/// The bindings a `for-of` pattern introduces. They live outside the
/// body's scope — rebound per iteration, never assigned by it.
fn collect_for_pattern_locals(pattern: &HirForPattern, out: &mut HashSet<LocalId>) {
    match pattern {
        HirForPattern::Identifier(id) => {
            out.insert(*id);
        }
        HirForPattern::Destructure(ids) => out.extend(ids.iter().copied()),
    }
}
