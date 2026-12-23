//! Per-statement loop / forward-progress classification.
//!
//! Entry: one [`HirStmtKind`] plus the function's address-taken set. Exit:
//! a [`LoopClass`] verdict the [`super::TerminationWalker`] reads to update
//! `has_loop` / `has_unproven_loop`. Pure and exhaustive — a new statement
//! kind breaks this build rather than defaulting to a silent
//! [`LoopClass::NotALoop`].

use axle_hir::stmt::HirStmtKind;

use axle_sema_facts::place::addr_taken::AddressTaken;

use super::counted_for::is_bounded_counted_for;

/// How one statement kind bears on the forward-progress proof.
#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum LoopClass {
    /// Not itself a loop. It may still *contain* one — the descent
    /// classifies the nested statement on its own.
    NotALoop,
    /// A loop whose forward progress this pass cannot prove.
    Unproven,
    /// A loop proven to make forward progress (a bounded counted `for`).
    Proven,
}

/// Classify one statement kind for the forward-progress proof.
///
/// Exhaustive by construction (CONV-003 / CONV-028): a new
/// [`HirStmtKind`] breaks this build instead of being silently read as
/// [`LoopClass::NotALoop`]. That silent default is the dangerous one — it
/// leaves `must_progress` true and lets LLVM delete a genuinely infinite
/// loop. The conservative answer for any new statement that can spin (a
/// loop, a backward jump, a retry) is [`LoopClass::Unproven`]: it costs an
/// optimisation and nothing else.
///
/// The compiler-inserted array statements (`FreeArray` / `DropArray` /
/// `ReclaimSlot` / `ArrayFill` / `ArrayCopy` / `ArrayMove`) classify as
/// `NotALoop`: the per-element walk codegen emits for them is a counted
/// loop over a length read at the loop head, so it always progresses.
pub(super) fn loop_class(kind: &HirStmtKind, addr_taken: &AddressTaken) -> LoopClass {
    match kind {
        HirStmtKind::ForLoop(fl) => match is_bounded_counted_for(fl, addr_taken) {
            true => LoopClass::Proven,
            false => LoopClass::Unproven,
        },
        HirStmtKind::While(_) | HirStmtKind::DoWhile(_) | HirStmtKind::ForOf(_) => {
            LoopClass::Unproven
        }
        HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::Return(_)
        | HirStmtKind::If(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::Synchronized(_)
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
        | HirStmtKind::Block(_)
        | HirStmtKind::LeaveTry(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => LoopClass::NotALoop,
    }
}
