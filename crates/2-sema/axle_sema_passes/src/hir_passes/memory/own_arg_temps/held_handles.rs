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

use super::operand::{Hold, Operand};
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

    /// What happens when `self` runs, then `next`.
    fn or(self, next: Self) -> Self {
        match self {
            Self::MayBeReleased => Self::MayBeReleased,
            Self::Stays => next,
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
    pub(super) fn name_the_handle_behind_a_pin(&mut self, lent: &mut HirExpr) -> Vec<HirStmt> {
        let decls = match lent.handle_read_through_mut() {
            Some(handle) => vec![self.fill_in_place(handle)],
            None => Vec::new(),
        };
        self.name_inside(lent);
        decls
    }

    /// What each operand needs to stay readable until the operation is over.
    ///
    /// ```text
    ///  join(h.part, h.replace(8))     read backwards:
    ///
    ///  h.replace(8)                   nothing runs after it
    ///  h.part                         `replace` runs after it, and may free the part
    /// ```
    ///
    /// `at_use` is what the operation itself does to the objects its operands are read from.
    pub(super) fn holds_of(&self, operands: &[Operand<'_>], at_use: HolderDuringUse) -> Vec<Hold> {
        if !operands.iter().any(|operand| self.is_borrowed(operand)) {
            return vec![Hold::Nothing; operands.len()];
        }

        let mut holds = Vec::with_capacity(operands.len());
        let mut later = HolderDuringUse::Stays;
        for operand in operands.iter().rev() {
            holds.push(self.hold_of(operand, later, at_use));
            later = later.or(self.holders_during_evaluation_of(operand.expr));
        }
        holds.reverse();
        holds
    }

    /// Whether `operand` is read from something another owner may release.
    fn is_borrowed(&self, operand: &Operand<'_>) -> bool {
        operand.is_lent_through_a_stored_handle() || self.is_a_look_at_a_stored_object(operand)
    }

    /// What `operand` needs, when the operands evaluated after it do `later` to the objects
    /// others hold, and the operation does `at_use`.
    fn hold_of(
        &self,
        operand: &Operand<'_>,
        later: HolderDuringUse,
        at_use: HolderDuringUse,
    ) -> Hold {
        if later == HolderDuringUse::MayBeReleased && self.is_a_look_at_a_stored_object(operand) {
            return Hold::Itself;
        }
        let its_handle = match operand.is_lent_through_a_stored_handle() {
            true => Hold::ItsHandle,
            false => Hold::Nothing,
        };
        match later.or(at_use) {
            HolderDuringUse::MayBeReleased => its_handle,
            HolderDuringUse::Stays => Hold::Nothing,
        }
    }

    fn holders_during_evaluation_of(&self, operand: &HirExpr) -> HolderDuringUse {
        let ProgramFacts { reach, facts, .. } = self.known;
        HolderDuringUse::of_call(reach.evaluation_releases_a_holder(operand, facts))
    }
}

#[cfg(test)]
#[path = "held_handles_tests.rs"]
mod tests;
