//! What a rewrite destroys — sema's invalidation domain.
//!
//! # Role
//!
//! A rewrite can invalidate a fact an earlier pass derived from the shape it
//! changed. A row declares what it destroys
//! ([`axle_sema_kernel::pass::ScheduledPass::invalidates`]) and the driver
//! applies it, so no pass author can omit the call. This module is the half the
//! kernel cannot supply: *which facts exist*, which are Axle's. The set is what
//! has been seen to go stale, not everything sema derives.
//!
//! # Applying an invalidation clears, it does not recompute
//!
//! [`apply`] clears the fact's bit in [`AnalysesRun`]; nothing re-runs the
//! producer. Before the producer it is harmless (the producer sets the bit when it
//! runs); after its last producer the bit stays false to the end of sema, and
//! `HirProgram::assert_analyses_ran` names it in a debug build.
//!
//! # Conservativity runs the opposite way to the kernel's
//!
//! [`Changed`](axle_sema_kernel::pass::Changed) answers `Yes` under doubt because
//! an extra invalidation only costs a recomputation. Here nothing recomputes, so
//! over-declaring is a false report, and a false report on a correct pipeline is
//! how a guard gets switched off. A row declares a fact only when it genuinely
//! breaks it; `axle_cli`'s `opt_floor_equivalence`, which runs the programs,
//! guards under-declaring.

use axle_hir::program::HirProgram;

/// A fact derived by one pass and read by another, which a rewrite can spoil.
///
/// A domain with one fact so far, so the next arrives as a row's declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SemaFact {
    /// The scope-exit cleanups match the allocations they were chosen for.
    ///
    /// `hir_passes::memory::drop_insertion` picks each cleanup's shape (`Free`,
    /// `FreeArray`, `DropOwnedObject`, `StackDtor`, a `RefcountDec`) from the
    /// binding's type **and its originating allocation**. A pass that later moves
    /// the storage (heap to frame, one array init shape to another) leaves a
    /// cleanup aimed at storage that is gone: a `free` of a frame address.
    DropPlan,
}

/// What one row destroys, and the one fact it may declare it keeps.
///
/// A set because a rewrite can spoil several facts; a struct, not a bitflag, so a
/// new fact forces a look at every constructor.
///
/// The body stamps (the template, arena and raise-set stamps of every function)
/// run the opposite way: a row that reports a change clears them **unless** it
/// declares [`Self::keeping_body_stamps`]. They are derived from every body and
/// from the call graph, so almost any rewrite spoils them, and a rewrite that
/// forgot to say so would leave a reader trusting a stale answer. Keeping them is
/// the declaration that has to be made, and made against a reading of what the row
/// touches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FactSet {
    drop_plan: bool,
    keeps_body_stamps: bool,
}

impl FactSet {
    /// Destroys none of the declared facts, and keeps nothing: a row carrying it
    /// still clears the body stamps when it reports a change.
    ///
    /// For a row that reads the program, or rewrites what no later pass concludes
    /// from; the row asserts nothing downstream derived anything from it.
    pub(crate) const NONE: Self = Self {
        drop_plan: false,
        keeps_body_stamps: false,
    };

    /// `self`, declaring that the row leaves every function's template, arena and
    /// raise-set stamps true of its body.
    ///
    /// The claim is that the row adds, removes and moves no allocation, no `throw`
    /// or `catch`, no call and no function, and changes no type definition. A row
    /// that only restructures control flow or an allocation's initialisation
    /// qualifies; one that substitutes a body or deletes a statement does not.
    /// The row that derives the stamps declares it too, since the clearing runs
    /// after the row and would undo what the row just published.
    pub(crate) const fn keeping_body_stamps(self) -> Self {
        Self {
            drop_plan: self.drop_plan,
            keeps_body_stamps: true,
        }
    }

    /// Destroys the named facts.
    pub(crate) fn of(facts: &[SemaFact]) -> Self {
        let mut set = Self::NONE;
        let mut i = 0;
        while i < facts.len() {
            match facts[i] {
                SemaFact::DropPlan => set.drop_plan = true,
            }
            i += 1;
        }
        set
    }

    /// Whether this set holds `fact`.
    pub(crate) fn holds(self, fact: SemaFact) -> bool {
        match fact {
            SemaFact::DropPlan => self.drop_plan,
        }
    }

    /// Whether the row declares the body stamps still true after it ran.
    pub(crate) fn keeps_body_stamps(self) -> bool {
        self.keeps_body_stamps
    }
}

/// Clear every fact in `facts` on `program` — the driver's hook.
///
/// Handed to each `Pipeline`, so it runs after any row that reported
/// [`Changed::Yes`](axle_sema_kernel::pass::Changed) and never from a pass body:
/// a pass cannot declare a fact and forget to act on it. The body stamps are
/// cleared here for every such row that does not keep them, so a row added to a
/// table is conservative until someone proves otherwise.
pub(crate) fn apply(program: &mut HirProgram, facts: FactSet) {
    if facts.holds(SemaFact::DropPlan) {
        program.analyses_run.drop_plan = false;
    }

    if !facts.keeps_body_stamps() {
        program.forget_body_stamps();
    }
}

/// Record that `fact` holds on `program`: the producer row's hook, so one module
/// writes the bit in both directions.
pub(crate) fn publish(program: &mut HirProgram, fact: SemaFact) {
    match fact {
        SemaFact::DropPlan => program.analyses_run.drop_plan = true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_none_holds_no_fact() {
        assert!(!FactSet::NONE.holds(SemaFact::DropPlan));
    }

    #[test]
    fn test_of_holds_exactly_what_it_was_given() {
        assert!(FactSet::of(&[SemaFact::DropPlan]).holds(SemaFact::DropPlan));
        assert!(!FactSet::of(&[]).holds(SemaFact::DropPlan));
    }

    #[test]
    fn test_publish_sets_the_fact_that_apply_clears() {
        let mut program = HirProgram::new();
        publish(&mut program, SemaFact::DropPlan);
        assert!(program.analyses_run.drop_plan);
        apply(&mut program, FactSet::of(&[SemaFact::DropPlan]));
        assert!(!program.analyses_run.drop_plan);
    }

    #[test]
    fn test_apply_clears_the_declared_fact() {
        let mut program = HirProgram::new();
        program.analyses_run.drop_plan = true;
        apply(&mut program, FactSet::of(&[SemaFact::DropPlan]));
        assert!(!program.analyses_run.drop_plan);
    }

    /// A row that reports a change clears the body stamps without declaring
    /// anything, and a row that keeps them leaves them standing.
    #[test]
    fn test_apply_clears_the_body_stamps_unless_the_row_keeps_them() {
        let mut program = HirProgram::new();
        program.record_body_stamps_fresh();
        apply(&mut program, FactSet::NONE.keeping_body_stamps());
        assert!(program.body_stamps_are_fresh());
        apply(&mut program, FactSet::NONE);
        assert!(!program.body_stamps_are_fresh());
    }

    /// Keeping the body stamps is no statement about the drop plan.
    #[test]
    fn test_keeping_body_stamps_still_destroys_what_it_declares() {
        let mut program = HirProgram::new();
        program.analyses_run.drop_plan = true;
        let row = FactSet::of(&[SemaFact::DropPlan]).keeping_body_stamps();
        apply(&mut program, row);
        assert!(!program.analyses_run.drop_plan);
    }

    /// And leaves a fact nobody declared alone — the half that keeps `apply`
    /// from being a blanket reset, which would clear the bit for every row and
    /// report staleness on a pipeline that has none.
    #[test]
    fn test_apply_leaves_an_undeclared_fact_standing() {
        let mut program = HirProgram::new();
        program.analyses_run.drop_plan = true;
        apply(&mut program, FactSet::NONE);
        assert!(program.analyses_run.drop_plan);
    }

    /// The arrangement the invariant names, replayed.
    ///
    /// `array_idioms` running after `drop_insertion`: the plan is drawn, the
    /// allocation shape is then rewritten, and the emitted `free` aims at a frame
    /// address. What makes that expensive is that nothing says so: a rare program
    /// dies, and the report is an exit code.
    ///
    /// Here the sequence is played on the bits alone, which is the whole claim:
    /// a producer publishes, a later rewrite that declares the fact clears it,
    /// and `assert_analyses_ran` has something to fail on. Written against the
    /// bits rather than by reordering the real table so the property is checked
    /// in one place instead of being re-derived from a pipeline someone must
    /// first break.
    #[test]
    fn test_a_rewrite_after_the_producer_leaves_the_fact_unavailable() {
        let mut program = HirProgram::new();
        // drop_insertion's `on_ran`.
        program.analyses_run.drop_plan = true;
        // A row that moves where a binding's storage lives, running after it.
        apply(&mut program, FactSet::of(&[SemaFact::DropPlan]));
        assert!(
            !program.analyses_run.drop_plan,
            "a rewrite that declares the drop plan must leave it unavailable, so \
             the debug invariant at the end of sema has something to report"
        );
    }

    /// The same rewrite *before* the producer costs nothing.
    ///
    /// The other half of the semantics, and the reason the three pre-check rows
    /// can declare the fact truthfully without reddening every build: clearing a
    /// fact that has not been derived yet is a statement with no consequence.
    /// Without this, the honest declaration would be indistinguishable from a
    /// false one.
    #[test]
    fn test_a_rewrite_before_the_producer_costs_nothing() {
        let mut program = HirProgram::new();
        apply(&mut program, FactSet::of(&[SemaFact::DropPlan]));
        // drop_insertion's `on_ran`, afterwards.
        program.analyses_run.drop_plan = true;
        assert!(program.analyses_run.drop_plan);
    }
}
