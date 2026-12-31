//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `Walker::handle_stmt` routes each statement to the cleanup it contributes:
//! a `VariableDecl` may register an owning binding (`handle_variable_decl`),
//! a `Return` / `Throw` flushes the current chain skipping bindings the
//! exit value still reads (`handle_return`, `handle_throw`), control-flow
//! statements recurse into their bodies. Split into its own file because the
//! per-binding ownership reasoning is the densest part of the walker.

use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::LaunchJoins;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirTryCatchStmt};
use axle_hir::visitor;
use axle_hir::visitor::HirStmtRewrite;

use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
use crate::hir_passes::memory::drop_insertion::ledger::scope::{
    CleanupEntry, DecidedBy, ExitPaths, ScopeSerial,
};
use crate::hir_passes::memory::drop_insertion::position::BlockPosition;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

impl Walker<'_> {
    /// Push a binding onto the innermost cleanup scope, or record a
    /// scope-imbalance diagnostic when the walker drifted from the
    /// block structure (should be unreachable). `pub(super)` so the
    /// per-binding handlers in `walk::decl` register through it.
    pub(in super::super) fn register_cleanup(&mut self, local: LocalId) {
        let scope = self.current_scope();
        self.register_release_in(local, scope, ExitPaths::EveryExit, DecidedBy::Declaration);
    }

    /// File the release an arm's stamped payload binder owes at the arm's end.
    ///
    /// A strong binder settles its count like any other name of the object. Every other
    /// shape files through the one release door, which withholds it when the arm gave the
    /// payload away: that receiver releases it and the arm owes nothing.
    pub(in super::super) fn register_binder_cleanup(&mut self, local: LocalId) {
        let Some(ty) = self.local_tys.get(&local).cloned() else {
            self.errors.push(SemanticError::cleanup_local_type_missing(
                local,
                self.fn_span,
            ));
            return;
        };
        if ty.is_strong_refcounted() {
            self.settle_binder_count(local);
            return;
        }
        // The binder took the field out of the scrutinee's union, so the move
        // itself is this body's acquisition — the door that states origins is
        // told so by the entry point it offers for it.
        self.file_release_acquired(local, ReleasePlan::ByType);
    }

    /// Rewrite a `try` with its body's floor recorded **and what it receives**,
    /// so an exception this `try` handles releases only what the body declared
    /// — the handler still reads everything declared before the `try` — while
    /// one no clause accepts reaches the `try` above, or leaves the function
    /// (`unwind::unwind_reach`). The catches and the finally are not inside
    /// the try they belong to, and see the enclosing frames.
    fn rewrite_try_catch(&mut self, tc: &mut HirTryCatchStmt) {
        let entered = TryFrame::open(&tc.catches, tc.finally_block.as_ref());
        self.exits.enter_handler(entered);
        self.rewrite_block(&mut tc.try_block);
        if self.exits.leave_handler().is_err() {
            self.report_drift();
        }
        for catch in &mut tc.catches {
            self.rewrite_block(&mut catch.body);
        }
        if let Some(finally_block) = tc.finally_block.as_mut() {
            self.rewrite_block(finally_block);
        }
    }

    /// Take over a source `defer` and push its body onto the innermost
    /// cleanup scope, at the position the source registered it.
    ///
    /// The pass owns the schedule from here on: each exit writes a copy of the
    /// body, walked where that exit runs it (`walk::cleanup_copy`), LIFO among
    /// the releases of the same frame, so a `defer b.close()` written under
    /// `let b` runs while `b` is still whole. Codegen sees no `Defer` statement
    /// at all.
    fn register_defer(&mut self, body: HirStmt) {
        let body = self.lower_deferred_drops(body);
        if self
            .exits
            .register(CleanupEntry::Defer(Box::new(body)))
            .is_err()
        {
            self.report_drift();
        }
    }

    /// The block the walk is inside — the innermost open frame.
    ///
    /// [`ScopeSerial::NONE_OPEN`] when the stack is empty, which no correct walk
    /// reaches.
    pub(in super::super) fn current_scope(&self) -> ScopeSerial {
        self.exits.innermost().unwrap_or(ScopeSerial::NONE_OPEN)
    }

    /// `true` when the block that serial names is still on the stack.
    pub(in super::super) fn scope_is_open(&self, serial: ScopeSerial) -> bool {
        self.exits.is_open(serial)
    }

    /// Register the cleanup a store hands to `local`, a name declared before it, in
    /// the block that serial names: the release is owed when *that* block exits.
    pub(in super::super) fn register_cleanup_in(&mut self, local: LocalId, serial: ScopeSerial) {
        self.register_release_in(local, serial, ExitPaths::EveryExit, DecidedBy::Store);
    }

    /// Register the release `local` owes, as `decided` it, at the exits `paths` names of
    /// the block that serial names, but those where a task may still read what it holds.
    ///
    /// The one place an entry that releases a name is made, so no kind of storage can
    /// leave the tasks out.
    pub(in super::super) fn register_release_in(
        &mut self,
        local: LocalId,
        serial: ScopeSerial,
        paths: ExitPaths,
        decided: DecidedBy,
    ) {
        let Some(paths) = self.exits_clear_of_tasks(local, paths) else {
            return;
        };
        let entry = match paths {
            ExitPaths::EveryExit => CleanupEntry::Release(local),
            ExitPaths::NormalExitsOnly => CleanupEntry::ReleaseAfterTasks(local),
            ExitPaths::RaisingExitsOnly => CleanupEntry::ReleaseOnRaise(local),
        };
        let filed = match decided {
            DecidedBy::Declaration => self.exits.register_in(serial, entry),
            DecidedBy::Store => {
                self.exits
                    .register_in_behind(serial, entry, CleanupEntry::is_deferred_body)
            }
        };
        if filed.is_err() {
            self.report_drift();
        }
    }

    /// The exits among `paths` where no task reads what `local` holds, `None` when there is
    /// none: the value leaks, and is never released under a task.
    ///
    /// | Its tasks | At a normal exit | Where the body raises |
    /// |---|---|---|
    /// | there is none, or none runs at a raise | released | released |
    /// | awaited ahead of every normal exit | released | kept |
    /// | one may outlive the frame | kept | kept |
    fn exits_clear_of_tasks(&self, local: LocalId, paths: ExitPaths) -> Option<ExitPaths> {
        let tasks = self.lent_to_tasks.get(&local).copied().unwrap_or_default();
        match (tasks, paths) {
            (LaunchJoins::Unproven, _) => Some(paths),
            (
                LaunchJoins::AwaitedAtEveryNormalExit,
                ExitPaths::EveryExit | ExitPaths::NormalExitsOnly,
            ) => Some(ExitPaths::NormalExitsOnly),
            (LaunchJoins::AwaitedAtEveryNormalExit, ExitPaths::RaisingExitsOnly)
            | (LaunchJoins::MayOutliveTheFrame, _) => None,
        }
    }

    /// Remove `local` from every open cleanup scope. Called only where the
    /// ledger reports that `local` stopped holding its backing's release, so
    /// the scope stack and the ledger cannot disagree about what will be
    /// emitted.
    pub(in super::super) fn drop_scope_entry(&mut self, local: LocalId) {
        self.exits
            .retract(|entry| entry.released_local() == Some(local));
    }

    pub(in super::super) fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                let flag = self.flag_intent(&decl);
                self.handle_variable_decl(decl, span, flag, out);
                self.settle_drop_flag(flag, span, out);
            }
            HirStmtKind::Return(expr) => self.handle_return(expr, span, out),
            HirStmtKind::Throw(throw) => self.handle_throw(throw, span, out),
            HirStmtKind::While(turn) => self.handle_while(turn, span, out),
            HirStmtKind::DoWhile(turn) => self.handle_do_while(turn, span, out),
            HirStmtKind::ForLoop(turn) => self.handle_for(turn, span, out),
            HirStmtKind::ForOf(turn) => self.handle_for_of(turn, span, out),
            // A `defer` is a registration, not an instruction: it emits nothing
            // here and its body is scheduled onto the current frame.
            HirStmtKind::Defer(body) => self.register_defer(*body),
            HirStmtKind::Break => {
                self.mark_hand_releases_jumped();
                self.leave_loop_by(HirStmtKind::Break, span, out);
            }
            HirStmtKind::Free(ptr) => self.free_stmt(ptr, span, out),
            HirStmtKind::Continue => {
                self.mark_hand_releases_jumped();
                self.leave_loop_by(HirStmtKind::Continue, span, out);
            }
            HirStmtKind::TryCatch(mut tc) => {
                self.settle_finally_drops(&tc, span, out);
                self.rewrite_try_catch(&mut tc);
                out.push(HirStmt::new(HirStmtKind::TryCatch(tc), span));
            }
            HirStmtKind::Expression(expr) => self.handle_expression(expr, span, out),
            HirStmtKind::If(branch) => {
                self.stamp_throwing_calls(&branch.condition, span);
                self.walk_parts(HirStmtKind::If(branch), span, out);
            }
            HirStmtKind::SuperCall(mut call) => {
                for argument in &call.args {
                    self.stamp_throwing_calls(argument, span);
                }
                self.stamp_super_call(&mut call, span);
                self.file_base_field_releases(span);
                self.walk_parts(HirStmtKind::SuperCall(call), span, out);
                if self.is_straight_line() {
                    self.field_stores.record_base_built();
                }
            }
            // Enumerated (no `other =>`): a new loop-bearing statement must
            // break compilation rather than skip `walk_loop_body`'s refcount
            // decrements.
            other @ (HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error) => {
                visitor::walk_stmt_rewrite(self, HirStmt::new(other, span), out);
            }
        }
    }

    /// Rewrite the blocks and the values `kind` holds, and keep the statement.
    fn walk_parts(&mut self, kind: HirStmtKind, span: Span, out: &mut Vec<HirStmt>) {
        visitor::walk_stmt_rewrite(self, HirStmt::new(kind, span), out);
    }

    /// Rewrite an expression statement, with what its store or its call releases around it.
    ///
    /// ```text
    ///  the names it gives a callee      marked, then off their release: a raise in the
    ///                                   call never releases what the callee took
    ///  its raising sites                stamped with what is owned after that
    ///  the store                        what it displaces is planned
    ///  ─────────── the statement ───────────
    ///  the release of what a local held, then of what a field held: the new value read a
    ///  live buffer, and a raise inside it left the place untouched
    /// ```
    fn handle_expression(&mut self, mut expr: HirExpr, span: Span, out: &mut Vec<HirStmt>) {
        out.extend(self.flag_moves_before(&expr, span));
        self.note_own_moves(&expr);
        self.stamp_throwing_calls(&expr, span);

        self.defuse_realiased_assigns(&expr, BlockPosition::Statement);
        self.reclaim_reassigned_local(&expr, span, out);
        self.flagged_store(&expr, span, out);
        self.rearm_after_hand_release(&expr);
        self.rearm_caller_owned_store(&expr);
        let displaced_local_release = mem::take(&mut self.store_epilogue);

        let displaced_field_release = self.handle_field_store(&expr, out);
        let carried_flag_write = self.carried_flag_after_store(&expr, span);
        self.file_written_field_release(&expr);
        self.reclaim_element_store(&mut expr, span, out);
        let around = self.around_hand_over(&expr, span);

        out.extend(around.before);
        self.walk_parts(HirStmtKind::Expression(expr), span, out);
        out.extend(displaced_local_release);
        out.extend(displaced_field_release);
        out.extend(carried_flag_write);
        out.extend(around.after);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExprKind;

    use super::*;
    use crate::hir_analyses::alloc_routing::ArrayBufferDrop;
    use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan};
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, owned_buffer, with_walker,
    };

    /// A hand-written `drop a` on a `new T[n]` binding becomes the same
    /// `DropArray` the scope-exit drop would have emitted — header offset and
    /// tier size included. The operand's own type cannot say either
    /// (`HeapOwned<i8>` is what a single object carries too), so a free that
    /// read the type released `base + ARRAY_HEADER_SIZE`.
    #[test]
    fn test_free_stmt_on_a_buffer_local_becomes_a_tier_correct_drop_array() {
        with_walker(|w| {
            // Filed through the ledger, as the declaration path does — the
            // plan lives on the backing, so there is no second table to seed.
            w.local_tys.insert(LocalId::new(0), owned_buffer());
            let _ = w.releases.claim(
                Backed::Local(LocalId::new(0)),
                ReleasePlan::Buffer(ArrayBufferDrop {
                    has_header: true,
                    huge_size: Some(4096),
                }),
            );
            let mut out = Vec::new();
            w.free_stmt(local_operand(LocalId::new(0)), Span::new(0, 1), &mut out);
            assert_eq!(out.len(), 1, "a local operand names no place to clear");
            match out.remove(0).kind {
                HirStmtKind::DropArray {
                    has_header,
                    free_size,
                    ..
                } => {
                    assert!(has_header, "a new T[n] buffer frees at its header base");
                    assert_eq!(
                        free_size,
                        Some(4096),
                        "an mmap'd buffer is unmapped at its exact size, not libc-freed"
                    );
                }
                other => panic!("expected a DropArray, got {other:?}"),
            }
        });
    }

    /// A raw `ptr<T>` keeps `Free`. No header precedes it, and aiming a free 16
    /// bytes earlier would hand the allocator an address it never returned.
    #[test]
    fn test_free_stmt_on_a_plain_pointer_stays_a_free() {
        with_walker(|w| {
            let mut out = Vec::new();
            let pointer = HirExpr::new(
                HirNodeId::new(7),
                Span::new(0, 1),
                HirType::Ptr(None),
                HirExprKind::Local(LocalId::new(7)),
            );
            w.free_stmt(pointer, Span::new(0, 1), &mut out);
            assert!(
                matches!(out.first().map(|s| &s.kind), Some(HirStmtKind::Free(_))),
                "an operand with no buffer plan must not gain a header offset"
            );
            assert_eq!(out.len(), 1, "a local operand names no place to clear");
        });
    }

    /// A hand `drop obj` on a tracked object local is the release its scope
    /// exit would have taken: destructor, then the block. A bare `Free` skipped
    /// the destructor, so every owned field the class released leaked.
    #[test]
    fn test_free_stmt_on_an_owned_object_local_runs_the_scope_exit_release() {
        with_walker(|w| {
            let class = TypeId::new(3);
            let object = HirType::HeapOwned(Box::new(HirType::User(class)));
            w.local_tys.insert(LocalId::new(5), object.clone());
            let operand = HirExpr::new(
                HirNodeId::new(5),
                Span::new(0, 1),
                object,
                HirExprKind::Local(LocalId::new(5)),
            );
            let mut out = Vec::new();
            w.free_stmt(operand, Span::new(0, 1), &mut out);
            assert!(
                matches!(
                    out.first().map(|s| &s.kind),
                    Some(HirStmtKind::DropOwnedObject {
                        class_id: Some(id),
                        nullable: true,
                        ..
                    }) if *id == class
                ),
                "an object local must be dropped through its class, under a null guard, got {:?}",
                out.first().map(|s| &s.kind)
            );
        });
    }

    /// The same object reached through a field may already have been emptied,
    /// so its release runs under a null guard.
    #[test]
    fn test_free_stmt_on_an_untracked_object_operand_is_a_guarded_drop() {
        with_walker(|w| {
            let class = TypeId::new(3);
            let mut out = Vec::new();
            let operand = HirExpr::new(
                HirNodeId::new(9),
                Span::new(0, 1),
                HirType::HeapOwned(Box::new(HirType::User(class))),
                HirExprKind::Local(LocalId::new(9)),
            );
            w.free_stmt(operand, Span::new(0, 1), &mut out);
            assert!(
                matches!(
                    out.first().map(|s| &s.kind),
                    Some(HirStmtKind::DropOwnedObject { nullable: true, .. })
                ),
                "an operand the pass does not track is released under a null guard"
            );
        });
    }

    /// `register_cleanup` with no open scope frame (the scope stack drifted
    /// from the block structure) records a typed `drop_insertion_scope_imbalance`
    /// diagnostic instead of indexing the empty stack.
    #[test]
    fn test_register_cleanup_empty_scope_pushes_imbalance_error() {
        // No scope pushed: the stack is empty.
        let errors = with_walker(|w| w.register_cleanup(LocalId::new(0)));
        assert_eq!(
            errors.len(),
            1,
            "register_cleanup on an empty scope stack must record a diagnostic, not panic"
        );
    }

    /// Every answer of the door, for a name no task reads, one whose tasks end ahead of the
    /// normal exits, and one a task may outlive the frame with.
    #[test]
    fn test_exits_clear_of_tasks_keeps_a_value_wherever_a_task_may_read_it() {
        const NAME: LocalId = LocalId::new(0);
        let every = ExitPaths::EveryExit;
        let normal = ExitPaths::NormalExitsOnly;
        let raising = ExitPaths::RaisingExitsOnly;
        let cases = [
            (LaunchJoins::Unproven, every, Some(every)),
            (LaunchJoins::Unproven, normal, Some(normal)),
            (LaunchJoins::Unproven, raising, Some(raising)),
            (LaunchJoins::AwaitedAtEveryNormalExit, every, Some(normal)),
            (LaunchJoins::AwaitedAtEveryNormalExit, normal, Some(normal)),
            (LaunchJoins::AwaitedAtEveryNormalExit, raising, None),
            (LaunchJoins::MayOutliveTheFrame, every, None),
            (LaunchJoins::MayOutliveTheFrame, normal, None),
            (LaunchJoins::MayOutliveTheFrame, raising, None),
        ];
        let errors = with_walker(|w| {
            for (tasks, asked, expected) in cases {
                w.lent_to_tasks.insert(NAME, tasks);
                assert_eq!(w.exits_clear_of_tasks(NAME, asked), expected, "{tasks:?}");
            }
        });
        assert!(errors.is_empty());
    }
}
