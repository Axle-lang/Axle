//! Naming the index of a slot a statement takes the object out of.
//!
//! ```text
//! drop a[next()];        let i = next();
//!                 ──►    drop a[i];        then a[i] = null
//! ```
//!
//! The release of the array walks its slots, so `drop_insertion` empties the slot a
//! `drop` or a `return` took: it spells the access a second time. An index that acts,
//! or that reads memory, cannot be spelled twice; its name can.
//!
//! Entry: a `drop` or a `return` of an element of an array the body names. Exit: the
//! same statement, over an index [`HirIndexExpr::names_a_stable_slot`] accepts.

use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirIndexExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::Binder;

impl Binder<'_> {
    /// Name the index of the slot `stmt` empties, and answer the declaration to
    /// place ahead of it. `None` when the access can be spelled twice as it is, or
    /// cannot be emptied at all.
    ///
    /// The array is then read after its index. An index that calls may have put
    /// another array in a field; the one it replaced is released by then.
    pub(super) fn name_index_of_an_emptied_slot(&mut self, stmt: &mut HirStmt) -> Option<HirStmt> {
        let slot = emptied_slot(stmt)?;
        let needs_a_name = slot.can_be_emptied() && !slot.names_a_stable_slot();
        needs_a_name.then(|| self.bind_to_temp(&mut slot.idx, naming::own_operand_temp))
    }
}

/// The slot of an array `stmt` takes an object out of: the one a `drop` releases, or
/// the one a `return` hands to the caller. A returned number, a value laid out in the
/// slot, and an object the array of a field holds stay where they are.
// Only these two statements empty a slot the program spelled.
#[allow(clippy::wildcard_enum_match_arm)]
fn emptied_slot(stmt: &mut HirStmt) -> Option<&mut HirIndexExpr> {
    match &mut stmt.kind {
        HirStmtKind::Free(dropped) => dropped.as_index_mut(),
        HirStmtKind::Return(Some(handed)) if matches!(handed.ty, HirType::HeapOwned(_)) => handed
            .as_index_mut()
            .filter(|slot| slot.names_a_slot_of_a_binding()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "emptied_slot_tests.rs"]
mod tests;
