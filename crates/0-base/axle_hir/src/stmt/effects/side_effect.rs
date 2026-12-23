//! What executing one statement does beyond the expressions it holds — the
//! statement-level twin of [`crate::expr::NodeEffect`].
//!
//! # Pipeline role
//!
//! A pass that keeps a fact about memory alive across a region (a hoisted
//! precheck, a `nofree` proof, a callee's write summary) must rule out every
//! statement that frees, runs hidden code or writes in bulk. The
//! compiler-inserted teardown family has no `Call` node for an expression walk
//! to find, so each of those passes would otherwise spell the family out
//! again; two spellings drift the day a release statement is added to one of them.
//! [`HirStmtKind::side_effect`] states the classification once and matches
//! exhaustively, so a new statement kind breaks this build until it is placed.
//!
//! # Entry / exit invariants
//!
//! Entry: any [`HirStmtKind`]. Exit: the effect of the statement **itself**; a
//! caller still descends into its expressions and nested blocks to reach what
//! they do.

use axle_hir_core::ty::HirType;

use crate::expr::HirExpr;
use crate::stmt::HirStmtKind;

/// The effect of executing one statement, its expressions and blocks excluded.
#[derive(Debug, Clone, Copy)]
pub enum StmtSideEffect<'a> {
    /// Releases storage or runs a destructor: one of the compiler-inserted
    /// teardown statements. A release hands a block back to the allocator,
    /// which may give it to the next allocation, and a destructor is arbitrary
    /// user code with a call's whole reach.
    Releases,
    /// Runs a base constructor (`super(...)`) with no `Call` node to classify.
    RunsBaseConstructor,
    /// Takes and releases a monitor: another thread holding it may change
    /// shared state between two of this thread's steps.
    Synchronizes,
    /// Stores elements of `target` in bulk — the fill, copy and move a counted
    /// loop was folded into. The length and the buffer stay where they are.
    WritesElements {
        /// The buffer written element by element.
        target: &'a HirExpr,
        /// The type of each element written.
        element: &'a HirType,
    },
    /// Nothing beyond its expressions and nested blocks.
    ThroughItsExpressions,
}

impl HirStmtKind {
    /// The effect of executing this statement — see [`StmtSideEffect`].
    ///
    /// Enumerated with no wildcard: every caller's unsafe default is
    /// [`StmtSideEffect::ThroughItsExpressions`], so a new kind must break this
    /// match rather than inherit it.
    pub fn side_effect(&self) -> StmtSideEffect<'_> {
        match self {
            HirStmtKind::Free(_)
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
            | HirStmtKind::DropClosureEnv { .. } => StmtSideEffect::Releases,
            HirStmtKind::SuperCall(_) => StmtSideEffect::RunsBaseConstructor,
            HirStmtKind::Synchronized(_) => StmtSideEffect::Synchronizes,
            HirStmtKind::ArrayFill(fill) => StmtSideEffect::WritesElements {
                target: &fill.dst,
                element: &fill.elem_ty,
            },
            HirStmtKind::ArrayCopy(copy) => StmtSideEffect::WritesElements {
                target: &copy.dst,
                element: &copy.elem_ty,
            },
            HirStmtKind::ArrayMove(shift) => StmtSideEffect::WritesElements {
                target: &shift.dst,
                element: &shift.elem_ty,
            },
            HirStmtKind::VariableDecl(_)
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
            | HirStmtKind::Error => StmtSideEffect::ThroughItsExpressions,
        }
    }
}
