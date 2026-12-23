//! Which operands of a bulk array statement are element-access bases.
//!
//! Entry: a statement kind. Exit: the operands that name the buffer the
//! statement reads or writes element by element, apart from the operands that
//! are plain values (bounds, the fill value).
//!
//! `array_idioms` folds `for i of lo..hi { dst[i] = src[i]; }` into one
//! statement whose `dst` and `src` are the receivers of the indexes the loop
//! held. A consumer that read the loop as an index receiver must read the
//! statement's bases the same way, or the rewrite changes its verdict.

use super::HirStmtKind;
use crate::expr::HirExpr;

/// The operands of a bulk array statement, sorted by what the statement does
/// with them.
#[derive(Debug, Clone)]
pub struct BulkArrayOperands<'a> {
    /// The buffers accessed element by element.
    pub bases: Vec<&'a HirExpr>,
    /// The operands that are values: the range bounds and the fill value.
    pub values: Vec<&'a HirExpr>,
}

impl HirStmtKind {
    /// The operands of a bulk array statement, or `None` for any other statement.
    ///
    /// Every kind is named, so a new bulk statement has to say what its bases are.
    pub fn bulk_array_operands(&self) -> Option<BulkArrayOperands<'_>> {
        match self {
            HirStmtKind::ArrayFill(fill) => Some(BulkArrayOperands {
                bases: vec![&fill.dst],
                values: vec![&fill.range.lo, &fill.range.hi, &fill.value],
            }),
            HirStmtKind::ArrayCopy(copy) => Some(BulkArrayOperands {
                bases: vec![&copy.dst, &copy.src],
                values: vec![&copy.range.lo, &copy.range.hi],
            }),
            HirStmtKind::ArrayMove(shift) => Some(BulkArrayOperands {
                bases: vec![&shift.dst, &shift.src],
                values: vec![&shift.range.lo, &shift.range.hi],
            }),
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
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }

    /// The buffers a bulk statement accesses element by element, each one the
    /// receiver of an index in the loop the statement replaced. Empty for every
    /// other statement.
    pub fn array_access_bases(&self) -> Vec<&HirExpr> {
        self.bulk_array_operands()
            .map(|operands| operands.bases)
            .unwrap_or_default()
    }
}
