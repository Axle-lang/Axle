//! Where a projection starts and what it names: whether a field chain is read
//! out of a refcounted block, and whether an element access names a slot that
//! can be addressed twice.

use super::{HirExpr, HirExprKind, HirIndexExpr};
use crate::ty::HirType;

impl HirExpr {
    /// `true` when `self` is a field-and-element chain (`a.b.c`, `a.b[i]`) and some
    /// field link of it is read out of a `Shared<T>` or `Weak<T>` payload, a null
    /// one included.
    ///
    /// Such a field belongs to a block every other handle also reaches, and the
    /// block's own teardown releases it when the last strong reference leaves:
    /// a release written through one handle is a second release. Bare values
    /// answer `false` — the question is about projections, not about the
    /// refcounted handle itself.
    pub fn is_projected_out_of_refcounted(&self) -> bool {
        let mut at = self;
        loop {
            if let HirExprKind::Field(field) = &at.kind {
                if matches!(
                    field.receiver.ty.peel_nullable(),
                    HirType::HeapShared(_) | HirType::HeapWeak(_)
                ) {
                    return true;
                }
                at = &field.receiver;
            } else if let HirExprKind::Index(slot) = &at.kind {
                // An element of a field is still read out of the block the field
                // lives in.
                at = &slot.receiver;
            } else {
                return false;
            }
        }
    }
}

impl HirIndexExpr {
    /// `true` when the access names a slot that stays the same slot if its
    /// address is spelled again: the array is a bare local or parameter and the
    /// index a literal or a bare local or parameter.
    ///
    /// A statement that releases such a slot can follow it with a store that
    /// empties it, without evaluating anything twice. Any other spelling
    /// (`make()[i]`, `a[next()]`) would run a side effect a second time, so it
    /// is left to the caller to treat as an access it cannot clear.
    pub fn names_a_stable_slot(&self) -> bool {
        let stable_array = matches!(
            self.receiver.kind,
            HirExprKind::Local(_) | HirExprKind::Param(_)
        );
        let stable_index = matches!(
            self.idx.kind,
            HirExprKind::IntLiteral(_) | HirExprKind::Local(_) | HirExprKind::Param(_)
        );
        stable_array && stable_index
    }
}
