//! The descent that stamps every loop payload of a body.
//!
//! Role: hold the set of locals visible at each statement, and hand the loop
//! payloads that set when they are stamped — a body's outer locals are what
//! decides whether an assignment smuggles an arena ref out of the iteration.
//!
//! Entry invariant: the caller passes the locals declared outside the body.
//! Exit invariant: every `HirLoopMeta` in the tree carries both scope halves,
//! stamped together by [`stamp_scope`] so they can never disagree.

use std::collections::HashSet;

use axle_hir::{HirBlock, HirElse, HirForPattern, HirLoopMeta, HirStmt, HirStmtKind, LocalId};

use super::run::body_qualifies;

pub(super) fn annotate_block(block: &mut HirBlock, outer_locals: &HashSet<LocalId>) {
    let mut visible = outer_locals.clone();
    for stmt in block.stmts.iter_mut() {
        annotate_stmt(stmt, &mut visible);
    }
}

fn annotate_stmt(stmt: &mut HirStmt, visible: &mut HashSet<LocalId>) {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(decl) => {
            visible.insert(decl.local);
        }
        HirStmtKind::While(w) => {
            stamp_scope(&mut w.meta, &w.body, visible);
            annotate_block(&mut w.body, visible);
        }
        HirStmtKind::DoWhile(dw) => {
            stamp_scope(&mut dw.meta, &dw.body, visible);
            annotate_block(&mut dw.body, visible);
        }
        HirStmtKind::ForLoop(fl) => {
            // The `for` init statement shares scope with the body
            // (see `stmt::loops::for_loop`). Locals declared in
            // init are outer to the body, so seed them before the
            // qualification check.
            let mut body_outer = visible.clone();
            if let Some(init) = &fl.init {
                collect_decl_locals_in_stmt(init, &mut body_outer);
            }
            stamp_scope(&mut fl.meta, &fl.body, &body_outer);
            annotate_block(&mut fl.body, &body_outer);
        }
        HirStmtKind::ForOf(fo) => {
            // The induction binding is bound once per iteration outside
            // the body, so it is outer to it — same treatment as a
            // `for` loop's init declarations.
            let mut body_outer = visible.clone();
            collect_for_pattern_locals(&fo.pattern, &mut body_outer);
            stamp_scope(&mut fo.meta, &fo.body, &body_outer);
            annotate_block(&mut fo.body, &body_outer);
        }
        HirStmtKind::If(i) => {
            annotate_block(&mut i.then_block, visible);
            match &mut i.else_arm {
                Some(HirElse::Block(b)) => annotate_block(b, visible),
                Some(HirElse::ElseIf(else_if)) => annotate_stmt(else_if, visible),
                None => {}
            }
        }
        HirStmtKind::Block(b) => annotate_block(b, visible),
        HirStmtKind::TryCatch(tc) => {
            annotate_block(&mut tc.try_block, visible);
            for c in tc.catches.iter_mut() {
                annotate_block(&mut c.body, visible);
            }
            if let Some(fb) = tc.finally_block.as_mut() {
                annotate_block(fb, visible);
            }
        }
        HirStmtKind::Synchronized(s) => annotate_block(&mut s.body, visible),
        // No loop payload to stamp here, or a sub-tree this pass does
        // not descend into. Enumerated explicitly (no wildcard) so a
        // new loop-bearing `HirStmtKind` forces a decision here.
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

/// Stamp both halves of a loop's arena scope, from one look at one body.
///
/// `arena_per_iteration` says the body's arena allocations are confined to the
/// iteration, so codegen may rewind at every exit edge.
/// `arena_finalizers_per_iteration` says that rewind has teardowns to run
/// first — and it is **implied by** the other, never independent: a body that
/// is not per-iteration scoped rewinds with its function, whose own watermark
/// pair covers it. Stamping the pair here, rather than letting two passes each
/// answer half, is what keeps a rewind from recycling storage whose destructor
/// has not run.
fn stamp_scope(meta: &mut HirLoopMeta, body: &HirBlock, outer: &HashSet<LocalId>) {
    meta.set_arena_per_iteration(body_qualifies(body, outer));
    meta.arena_finalizers_per_iteration =
        meta.arena_per_iteration && axle_hir::block_registers_arena_finalizer(body);
}
