//! The operands whose object may be released while the call they are lent to runs.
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
//! Entry: the operands of one operation, in evaluation order. Exit: for each, whether
//! the handle it is read through has to be named.

use axle_hir::expr::HirExpr;
use axle_hir::stmt::HirStmt;

use super::operand::Operand;
use super::{Binder, ProgramFacts};

/// Whether the object behind an operand outlives its use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HolderDuringUse {
    /// Nothing evaluated from the operand to its use releases an object.
    Stays,
    /// The call, or an operand evaluated after this one, may release it.
    MayBeReleased,
}

impl HolderDuringUse {
    /// Read off what the program says of the call: whether it may release a holder.
    pub(super) fn of_call(releases_a_holder: bool) -> Self {
        match releases_a_holder {
            true => Self::MayBeReleased,
            false => Self::Stays,
        }
    }
}

impl Binder<'_> {
    /// What running `call` does to the objects its arguments are read from.
    pub(super) fn holders_during(&self, call: &HirExpr) -> HolderDuringUse {
        let ProgramFacts { reach, facts, .. } = self.known;
        HolderDuringUse::of_call(reach.call_releases_a_holder(call, facts))
    }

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
    pub(super) fn name_the_handle_behind_a_pin(&mut self, lent: &mut HirExpr) -> Option<HirStmt> {
        let name = lent
            .handle_read_through_mut()
            .map(|handle| self.fill_in_place(handle));
        self.name_inside(lent);
        name
    }

    /// [`HolderDuringUse`] of each operand, `at_use` being what the operation itself
    /// does. An operand that is read through no stored handle is not asked about.
    pub(super) fn holders_after_each(
        &self,
        operands: &[Operand<'_>],
        at_use: HolderDuringUse,
    ) -> Vec<HolderDuringUse> {
        let handles: Vec<bool> = operands
            .iter()
            .map(|operand| operand.is_lent_through_a_stored_handle())
            .collect();
        let Some(first) = handles.iter().position(|&handle| handle) else {
            return vec![HolderDuringUse::Stays; operands.len()];
        };
        let mut during = vec![at_use; operands.len()];
        for index in (first + 1..operands.len()).rev() {
            let evaluated = &*operands[index].expr;
            let released = during[index] == HolderDuringUse::MayBeReleased
                || self
                    .known
                    .reach
                    .evaluation_releases_a_holder(evaluated, self.known.facts);
            if released {
                during[index - 1] = HolderDuringUse::MayBeReleased;
            }
        }
        during
    }
}

#[cfg(test)]
#[path = "held_handles_tests.rs"]
mod tests;
