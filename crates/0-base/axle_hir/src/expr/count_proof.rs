//! The one door onto what sema proved about an array allocation's element count.
//!
//! Two expression kinds allocate an array from a run-time count: `new T[n]` and
//! the headered `T[n](v)`. Each carries the same two guards in codegen (the
//! sign test and the size-overflow trap), so each carries the same
//! [`ArrayCountProof`], and `hir_analyses::array_count_check_downgrade` is the
//! only writer of either.
//!
//! Entry: any expression kind. Exit: [`None`] / a no-op for every kind that does
//! not allocate from a count.

use super::{HirExpr, HirExprKind};
use crate::program::ArrayCountProof;

impl HirExprKind {
    /// The element-count expression of a counted array allocation, or `None` for
    /// any other expression.
    pub fn array_count(&self) -> Option<&HirExpr> {
        if let HirExprKind::NewArray(array) = self {
            return Some(&array.count);
        }
        if let HirExprKind::ArrayRepeat { count, .. } = self {
            return Some(count);
        }
        None
    }

    /// What the allocation currently records about its count, or `None` for an
    /// expression that is not a counted array allocation.
    pub fn array_count_proof(&self) -> Option<ArrayCountProof> {
        if let HirExprKind::NewArray(array) = self {
            return Some(ArrayCountProof {
                check: array.runtime_check,
                ceiling: *array.count_ceiling,
            });
        }
        if let HirExprKind::ArrayRepeat { count_proof, .. } = self {
            return Some(*count_proof);
        }
        None
    }

    /// Conclude what is known about the allocation's count — the one write door
    /// of the sign guard and the ceiling on both kinds (CONV-040). A kind that
    /// allocates from no count is left untouched.
    pub fn set_array_count_proof(&mut self, proof: ArrayCountProof) {
        if let HirExprKind::NewArray(array) = self {
            array.runtime_check = proof.check;
            array.set_count_ceiling(proof.ceiling);
        } else if let HirExprKind::ArrayRepeat { count_proof, .. } = self {
            *count_proof = proof;
        }
    }
}
