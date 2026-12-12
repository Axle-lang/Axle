//! The rows of the appearance walk ([`super`]) for an array of arrays: a scalar
//! read or written through the buffer one of a candidate's slots holds.
//!
//! `arr[i][j]`, `arr[i].length` and `arr[i][j] = v` use the inner buffer's
//! address and drop it inside the expression, so the slot keeps the one name of
//! that buffer and the teardown's walk stays the only release of it. A value
//! that can carry storage is refused: an object read out of, or written into,
//! an inner buffer is somebody's the walk does not follow.
//!
//! Entry: one expression or write target the walk is visiting. Exit: the
//! indices still owed a visit, or `None` when the row does not apply.

use axle_hir::expr::{HirExpr, HirLValue};
use axle_hir::visitor::HirVisit;

use super::Disqualifier;

/// The two indices a use through a slot's buffer carries: the slot's, then the
/// inner buffer's (`None` for a header read).
pub(super) struct ThroughSlot<'e> {
    pub(super) slot: &'e HirExpr,
    pub(super) inner: Option<&'e HirExpr>,
}

impl Disqualifier<'_> {
    /// The indices of `e` when it reads a scalar through the buffer a
    /// candidate's slot holds — `arr[i][j]` or `arr[i].length`.
    pub(super) fn scalar_read_through_slot<'e>(&self, e: &'e HirExpr) -> Option<ThroughSlot<'e>> {
        let through = e.scalar_read_through_buffer()?;
        let (_, slot) = self.element_read(through.buffer)?;
        Some(ThroughSlot {
            slot,
            inner: through.index,
        })
    }

    /// The indices of `lvalue` when it writes a scalar into the buffer a
    /// candidate's slot holds — `arr[i][j] = v`, `arr[i][j] += v`. The buffer
    /// stays in its slot; one of its scalars changes.
    pub(super) fn scalar_write_through_slot<'e>(
        &self,
        lvalue: &'e HirLValue,
    ) -> Option<ThroughSlot<'e>> {
        let through = lvalue.scalar_write_into_buffer()?;
        let (_, slot) = self.element_read(through.buffer)?;
        Some(ThroughSlot {
            slot,
            inner: through.index,
        })
    }

    /// Clear a use through a slot's buffer: only its indices are examined,
    /// since either may read another candidate (`a[b[0]][0]`).
    pub(super) fn accept_through_slot(&mut self, through: ThroughSlot<'_>) {
        self.accept_borrowed_element(through.slot);
        if let Some(inner) = through.inner {
            self.visit_expr(inner);
        }
    }
}
