//! What a rewrite destroys — sema's invalidation domain.
//!
//! # Role
//!
//! A pass that rewrites the HIR can invalidate a fact an earlier pass derived
//! from the shape it just changed. The kernel has the machinery for that: a row
//! declares what it destroys ([`axle_sema_kernel::pass::ScheduledPass::invalidates`])
//! and the driver applies it, so there is no call a pass author can omit. This
//! module is the half the kernel cannot supply — *which facts exist*, since they
//! are Axle's and not the scheduler's.
//!
//! Every fact here is one a real bug went through. This is not a taxonomy of
//! everything sema derives; it is the set of things that have been observed to go
//! stale, and it grows one incident at a time.
//!
//! # Applying an invalidation clears, it does not recompute
//!
//! [`apply`] clears the fact's bit in [`AnalysesRun`]. Nothing re-runs the pass
//! that produced it. That makes the effect of an invalidation depend on where it
//! lands:
//!
//! - **Before the fact's producer** — harmless. The producer sets the bit when
//!   it runs, so clearing it earlier is a statement with no consequence, which is
//!   exactly right: rewriting an allocation before the drop plan is drawn cannot
//!   invalidate a plan that does not exist yet.
//! - **After its last producer** — the bit stays false to the end of sema, and
//!   `HirProgram::assert_analyses_ran` names it in a debug build.
//!
//! # Direction of conservativity — the opposite of the kernel's
//!
//! [`Changed`](axle_sema_kernel::pass::Changed) tells a pass to answer `Yes`
//! under doubt, because an extra invalidation costs a recomputation and nothing
//! else. **That reasoning does not carry here.** Nothing recomputes, so a fact
//! declared by a pass that did not really break it is not a wasted recomputation
//! — it is a false report, and a false report on a correct pipeline is how a
//! guard gets switched off.
//!
//! So a row declares a fact only when it genuinely breaks it, and the guard
//! against under-declaring is not this doc: it is
//! `axle_cli`'s `opt_floor_equivalence`, which runs the programs. The day a fact
//! can be recomputed on demand, the kernel's direction returns and this note goes
//! with it.

use axle_hir::HirProgram;

/// A fact derived by one pass and read by another, which a rewrite can spoil.
///
/// One variant so far. It is here because it has already cost a crash, and
/// naming the domain for one fact is what lets the second arrive as a row's
/// declaration instead of another incident.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SemaFact {
    /// The scope-exit cleanups match the allocations they were chosen for.
    ///
    /// `hir_passes::memory::drop_insertion` picks each cleanup's shape — `Free`,
    /// `FreeArray`, `DropOwnedObject`, `StackDtor`, a `RefcountDec` — from the
    /// binding's type **and its originating allocation**. A pass that afterwards
    /// moves a binding's storage (heap to frame, one array init shape to
    /// another) leaves a cleanup aimed at storage that is no longer there.
    ///
    /// Observed: with `array_idioms` moved past the checks, `drop_insertion`
    /// emits `free(%arr)` for a heap local and `alloc_routing` then routes the
    /// same local to an `alloca [10 x i32]`. The program frees a frame address
    /// and dies.
    DropPlan,
}

/// What one row destroys.
///
/// A set rather than a single fact because a rewrite can spoil several, and an
/// explicit struct rather than a bitflag so a new fact cannot be added without
/// every constructor here being looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FactSet {
    drop_plan: bool,
}

impl FactSet {
    /// Destroys nothing.
    ///
    /// The answer for a row that reads the program, or rewrites it in ways no
    /// later pass draws a conclusion from. It is a claim like any other — the
    /// row is asserting that nothing downstream derived anything from what it
    /// changed.
    pub(crate) const NONE: Self = Self { drop_plan: false };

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
}

/// Clear every fact in `facts` on `program` — the driver's hook.
///
/// Handed to each `Pipeline` at construction, so it runs after any row that
/// reported [`Changed::Yes`](axle_sema_kernel::pass::Changed) and never from a
/// pass body. A pass therefore has no way to declare a fact and then forget to
/// act on it, which is the whole reason the declaration lives on the row.
pub(crate) fn apply(program: &mut HirProgram, facts: FactSet) {
    if facts.holds(SemaFact::DropPlan) {
        program.analyses_run.drop_plan = false;
    }
}

/// Record that `fact` holds on `program` — the producer row's hook, the
/// counterpart of [`apply`] so one module writes the bit in both directions.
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
    /// address. What makes that expensive is that nothing says so — one sample in
    /// nine hundred and fifty dies, and the report is an exit code.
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
