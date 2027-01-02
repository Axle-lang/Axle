//! Naming the counted handle an operand is read through.
//!
//! An argument is lent: the caller raises no count for it, because the caller's own
//! place outlives the call. A field or an element does not promise that, the callee
//! may store over it. So the handle read there is given a name, which takes a count:
//!
//! ```text
//! replace(mut h, h.node)          let t = h.node;            one count more
//!                          ──►    replace(mut h, t)
//!                                                            given back with t
//! ```
//!
//! What is read through the handle needs the same: `h.node.leaf` becomes `t.leaf`.
//!
//! Entry: an operand whose [`Hold`](super::operand::Hold) is its handle. Exit: the
//! declaration of the name, and the operand read through it.

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirStmt;

use super::Binder;

impl Binder<'_> {
    /// Name the handle `lent` is read through, then lift what is left of it.
    pub(super) fn name_the_handle(&mut self, lent: &mut HirExpr) -> Vec<HirStmt> {
        let mut decls = match lent.handle_read_through_mut() {
            Some(handle) => self.name_owed(handle),
            None => Vec::new(),
        };
        decls.extend(self.lift_operand(lent));
        decls
    }

    /// [`Self::name_the_handle`] for an operand that cannot move: the name is declared ahead of
    /// the statement, and takes the handle where the operand stands.
    pub(super) fn name_the_handle_behind_a_pin(&mut self, lent: &mut HirExpr) -> Vec<HirStmt> {
        let decls = match lent.handle_read_through_mut() {
            Some(handle) => vec![self.fill_in_place(handle)],
            None => Vec::new(),
        };
        self.name_inside(lent);
        decls
    }
}

#[cfg(test)]
#[path = "held_handles_tests.rs"]
mod tests;
