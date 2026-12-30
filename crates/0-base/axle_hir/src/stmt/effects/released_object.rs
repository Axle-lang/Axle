//! The operand of a statement that releases one heap object.
//!
//! # Pipeline role
//!
//! A destructor releases each owned field of `self` with `Free`,
//! `DropOwnedObject` or `DropTraitObject`; the three differ in the allocator
//! and the teardown they run, not in what they release. A pass that asks
//! whether such a release names a particular place (a field folded into its
//! parent) reads the operand here instead of spelling the three shapes again.
//!
//! # Entry / exit invariants
//!
//! Entry: any [`HirStmtKind`]. Exit: the operand of the three single-object
//! releases, or of the one a program writes by hand, `None` for every other
//! kind.

use axle_hir_core::verdict::ArrayElementCleanup;

use crate::expr::HirExpr;
use crate::stmt::HirStmtKind;

impl HirStmtKind {
    /// The object a `Free`, `DropOwnedObject` or `DropTraitObject` releases.
    ///
    /// Enumerated with no wildcard, so a new release statement must be placed
    /// here before the build accepts it.
    pub fn released_object(&self) -> Option<&HirExpr> {
        match self {
            HirStmtKind::Free(operand) => Some(operand),
            HirStmtKind::DropOwnedObject { ptr, .. } | HirStmtKind::DropTraitObject { ptr, .. } => {
                Some(ptr)
            }
            HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }

    /// The buffer a block-only `free_array` releases.
    ///
    /// A free carrying a per-element cleanup is refused, so that no caller
    /// forgets it: whoever reuses the block (`realloc`) moves its elements
    /// instead of destroying them.
    pub fn freed_array_block(&self) -> Option<&HirExpr> {
        if let HirStmtKind::FreeArray {
            ptr,
            element_cleanup: ArrayElementCleanup::None,
        } = self
        {
            return Some(ptr);
        }
        None
    }

    /// The operand of a `drop` the program writes: a `Free`, and never a
    /// release a pass inserted.
    ///
    /// Enumerated with no wildcard, so a new statement kind must say whether
    /// it is a hand-written `drop` before the build accepts it.
    pub fn dropped_by_hand(&self) -> Option<&HirExpr> {
        match self {
            HirStmtKind::Free(operand) => Some(operand),
            HirStmtKind::FreeArray { .. }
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
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }
}
