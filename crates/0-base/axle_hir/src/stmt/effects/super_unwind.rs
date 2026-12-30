//! What a `super(…)` replays when the base constructor throws: the one statement that
//! runs a callee itself, so the one statement with an unwind edge of its own.
//!
//! Every other raising site is an expression and carries its edge there. The descent over
//! operands does not reach either list: a pass that rewrites or reads releases asks both.

use crate::stmt::{HirStmt, HirStmtKind};

impl HirStmt {
    /// The releases this statement's own edge replays; empty for every statement that is
    /// not a stamped `super(…)`.
    pub fn unwind_cleanups(&self) -> &[HirStmt] {
        let HirStmtKind::SuperCall(call) = &self.kind else {
            return &[];
        };
        call.unwind.cleanups()
    }

    /// The same list, for an edit applied to **every site of the set** (see
    /// [`crate::expr::UnwindEdge::cleanups_mut_keeping_set`]). `None` when there is nothing
    /// to edit, so a rewrite never stamps a site that had no list.
    pub fn unwind_cleanups_mut_keeping_set(&mut self) -> Option<&mut Vec<HirStmt>> {
        let HirStmtKind::SuperCall(call) = &mut self.kind else {
            return None;
        };
        let is_stamped = !call.unwind.is_empty();
        is_stamped.then(|| call.unwind.cleanups_mut_keeping_set())
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::CleanupSetId;

    use crate::stmt::HirSuperCall;

    use super::*;

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn super_replaying(cleanups: Vec<HirStmt>) -> HirStmt {
        let mut call = HirSuperCall::default();
        call.unwind.set(cleanups, CleanupSetId::UNSHAREABLE);
        stmt(HirStmtKind::SuperCall(call))
    }

    #[test]
    fn test_unwind_cleanups_of_a_stamped_super_are_read_and_edited() {
        let mut call = super_replaying(vec![stmt(HirStmtKind::Break)]);
        assert_eq!(call.unwind_cleanups().len(), 1);

        let list = call.unwind_cleanups_mut_keeping_set();
        list.expect("a stamped edge has a list")
            .push(stmt(HirStmtKind::Continue));

        assert_eq!(call.unwind_cleanups().len(), 2);
    }

    #[test]
    fn test_unwind_cleanups_of_an_unstamped_super_offer_nothing_to_edit() {
        let mut call = super_replaying(Vec::new());
        assert!(call.unwind_cleanups().is_empty());
        assert!(call.unwind_cleanups_mut_keeping_set().is_none());
    }

    #[test]
    fn test_unwind_cleanups_of_another_statement_are_none() {
        let mut jump = stmt(HirStmtKind::Break);
        assert!(jump.unwind_cleanups().is_empty());
        assert!(jump.unwind_cleanups_mut_keeping_set().is_none());
    }
}
