//! The program-level pass driver: it runs the table, and it is the one that
//! invalidates.
//!
//! # Role
//!
//! [`Schedule`](super::Schedule) drives a phase's worth of passes whose
//! results only accumulate. A `Pipeline` drives passes that **rewrite** the
//! unit, which is a different problem: after a rewrite, the facts derived from
//! the old shape are stale, and something has to say so.
//!
//! That something is this driver. A pass declares what it destroys
//! ([`ScheduledPass::invalidates`]) and reports whether it destroyed anything
//! ([`Changed`]); the pipeline calls the caller-supplied
//! [`ApplyInvalidation`] after every run that answers [`Changed::Yes`]. The
//! pass never holds the invalidation itself, so there is no call it can omit —
//! the guarantee is structural rather than remembered.
//!
//! On top of that it carries what a program-level table needs and a
//! phase-level one does not: the three edge kinds of
//! [`check_order`](super::order::check_order) — `requires`, `provides` (so a
//! wrapper entry can re-export the labels of the sub-schedule it drives, and a
//! later entry can depend on them across the phase boundary) and `forbids`
//! (the negative precondition: "this pass must run before that one, because
//! that one erases the shape this one matches on"). A table that violates any
//! of them never becomes a `Pipeline`.
//!
//! # Entry / exit invariants
//!
//! [`Pipeline::try_new`] is the sole constructor and validates the whole table
//! in every build profile, so a live `Pipeline` is well-ordered by
//! construction. Execution follows the declared order and never re-sorts.
//! [`Pipeline::run`] makes one pass over the table;
//! [`Pipeline::run_to_fixpoint`] repeats until a whole round rewrites nothing,
//! and refuses with [`KernelError::NotConverged`] rather than looping when a
//! pass never settles.
//!
//! Language-agnostic (L0, R-09): the unit, sink, gating context and
//! invalidation domain are all the caller's types.

use super::contract::{Changed, ScheduledPass};
use super::order::{check_order, OrderSpec, PassTier};
use crate::error::KernelError;
use axle_common::{timed, Profiler};

/// Profiler nesting depth of a program-level pass — one above the phase-level
/// [`Schedule`](super::Schedule), which times its own entries at depth 2.
const PIPELINE_DEPTH: u8 = 1;

/// How a caller applies an invalidation to its unit.
///
/// Supplied once at construction, so the driver can invalidate on the pass's
/// behalf. Owning it (rather than borrowing) lets a `Pipeline` be built once
/// and outlive the frame that described it.
pub type ApplyInvalidation<U, Inv> = Box<dyn Fn(&mut U, Inv)>;

/// One entry of a program-level table: a pass plus its position constraints.
///
/// The three label lists are the ordering contract
/// ([`check_order`](super::order::check_order)); `gate` decides whether the
/// entry runs at all given the context `C`. A gated-off entry is skipped
/// whole: it neither runs nor invalidates.
pub struct PipelineEntry<U, S, C, Inv> {
    /// Stable label; doubles as the entry id and the timing name.
    pub label: &'static str,
    /// What this entry is permitted to do to the unit. Carries the two tier
    /// rules [`check_order`] enforces, so a table cannot leave optional work
    /// upstream of a verifier or let mandatory work depend on it.
    pub tier: PassTier,
    /// Labels that must be available before this entry runs.
    pub requires: &'static [&'static str],
    /// Labels this entry makes available beyond its own — the contents of a
    /// sub-schedule it wraps.
    pub provides: &'static [&'static str],
    /// Labels that must **not** have run before this entry.
    pub forbids: &'static [&'static str],
    /// Run predicate over the gating context.
    pub gate: fn(&C) -> bool,
    /// The pass itself, which declares what it destroys.
    pub pass: Box<dyn ScheduledPass<U, S, Inv>>,
}

impl<U, S, C, Inv> PipelineEntry<U, S, C, Inv> {
    /// The order-relevant face of this entry, for validation.
    fn order_spec(&self) -> OrderSpec {
        OrderSpec {
            label: self.label,
            tier: self.tier,
            requires: self.requires,
            provides: self.provides,
            forbids: self.forbids,
        }
    }
}

/// What one pass did over a whole [`Pipeline::run`] /
/// [`Pipeline::run_to_fixpoint`].
///
/// `changed` is also the number of invalidations the driver applied on this
/// pass's behalf — one per changed run, by construction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassRun {
    /// The pass label.
    pub label: &'static str,
    /// Executions (gated-off rounds do not count).
    pub runs: u32,
    /// Executions that answered [`Changed::Yes`], each of which invalidated.
    pub changed: u32,
}

/// The tally of a whole drive: what ran, how often, and how often it rewrote
/// something.
///
/// This is what a `--emit=pass-timings` style report reads, beside the
/// [`Profiler`] samples the same run recorded under each pass's label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineReport {
    /// One entry per table entry, in declared order.
    pub passes: Vec<PassRun>,
    /// Rounds over the whole table (always 1 for [`Pipeline::run`]).
    pub rounds: u32,
}

impl PipelineReport {
    /// Invalidations applied over the whole drive — the sum of the per-pass
    /// changed counts.
    pub fn invalidations(&self) -> u32 {
        self.passes.iter().map(|p| p.changed).sum()
    }
}

/// An ordered table of rewriting passes, plus the invalidation the driver
/// applies for them.
pub struct Pipeline<U, S, C, Inv> {
    entries: Vec<PipelineEntry<U, S, C, Inv>>,
    apply_invalidation: ApplyInvalidation<U, Inv>,
}

impl<U, S, C, Inv> Pipeline<U, S, C, Inv> {
    /// Build a pipeline from its entries, in run order, verifying the whole
    /// ordering contract first.
    ///
    /// Validation happens here — the sole constructor — so it holds in every
    /// build profile; it never reorders (order is authored, not inferred).
    ///
    /// # Errors
    /// The first ordering violation, as [`KernelError::ScheduleMissingRequire`],
    /// [`KernelError::ScheduleDuplicateLabel`] or
    /// [`KernelError::ScheduleForbiddenPredecessor`].
    pub fn try_new(
        entries: Vec<PipelineEntry<U, S, C, Inv>>,
        apply_invalidation: ApplyInvalidation<U, Inv>,
    ) -> Result<Self, KernelError> {
        check_order(entries.iter().map(PipelineEntry::order_spec))?;
        Ok(Self {
            entries,
            apply_invalidation,
        })
    }

    /// The pass labels in run order — the basis for an "order == chain" test
    /// that pins the sequence against an accidental reordering.
    pub fn labels(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|e| e.label)
    }

    /// Run every gated-in pass once, in declared order, invalidating after
    /// each one that reports [`Changed::Yes`].
    ///
    /// Takes `&mut self` because a pass may carry state across rounds; the
    /// table itself is never modified.
    pub fn run(
        &mut self,
        unit: &mut U,
        sink: &mut S,
        ctx: &C,
        prof: Option<&Profiler>,
    ) -> PipelineReport {
        let mut passes = self.empty_tally();
        let _ = self.run_round(unit, sink, ctx, prof, &mut passes);
        PipelineReport { passes, rounds: 1 }
    }

    /// Repeat the whole table until a round rewrites nothing, at most `budget`
    /// rounds.
    ///
    /// A pass that keeps reporting [`Changed::Yes`] is a pass whose rewrite is
    /// not idempotent — either it oscillates, or it re-does work it should
    /// have recognised as done. Reported rather than looped: the caller keeps
    /// a unit that is *valid* (every applied rewrite was invalidated for) but
    /// not proven settled, so it can fall back to the un-optimised path
    /// instead of running forever.
    ///
    /// # Errors
    /// [`KernelError::NotConverged`] when `budget` rounds all rewrote
    /// something — including the degenerate `budget == 0`, which proves
    /// nothing and so cannot report convergence.
    pub fn run_to_fixpoint(
        &mut self,
        unit: &mut U,
        sink: &mut S,
        ctx: &C,
        prof: Option<&Profiler>,
        budget: u32,
    ) -> Result<PipelineReport, KernelError> {
        let mut passes = self.empty_tally();
        let mut rounds = 0;
        while rounds < budget {
            rounds += 1;
            match self.run_round(unit, sink, ctx, prof, &mut passes) {
                Changed::No => return Ok(PipelineReport { passes, rounds }),
                Changed::Yes => {}
            }
        }
        Err(KernelError::NotConverged { rounds, budget })
    }

    /// A zeroed tally, one slot per entry, in declared order.
    fn empty_tally(&self) -> Vec<PassRun> {
        self.entries
            .iter()
            .map(|e| PassRun {
                label: e.label,
                runs: 0,
                changed: 0,
            })
            .collect()
    }

    /// One walk over the table, accumulating into `tally`. Reports whether any
    /// pass rewrote something, which is what tells a fixpoint drive to stop.
    fn run_round(
        &mut self,
        unit: &mut U,
        sink: &mut S,
        ctx: &C,
        prof: Option<&Profiler>,
        tally: &mut [PassRun],
    ) -> Changed {
        // Split the borrow: the entries are walked mutably while the
        // invalidation hook is called, and they are disjoint fields.
        let Self {
            entries,
            apply_invalidation,
        } = self;
        let mut round = Changed::No;
        for (entry, slot) in entries.iter_mut().zip(tally.iter_mut()) {
            if !(entry.gate)(ctx) {
                continue;
            }
            let pass = &mut entry.pass;
            let changed = timed(prof, entry.label, PIPELINE_DEPTH, || pass.run(unit, sink));
            slot.runs += 1;
            match changed {
                Changed::Yes => {
                    slot.changed += 1;
                    // The pass declared it; the driver applies it. This is the
                    // whole point of the type: there is no call site inside
                    // the pass that could have been left out.
                    apply_invalidation(unit, entry.pass.invalidates());
                    round = Changed::Yes;
                }
                Changed::No => {}
            }
        }
        round
    }
}

#[cfg(test)]
mod tests {
    use super::super::contract::FnPass;
    use super::*;

    /// A toy invalidation domain: two groups, told apart so a test can check
    /// *which* one was invalidated, not merely that something was.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Group {
        ControlFlow,
        Ownership,
    }

    #[derive(Debug, Default)]
    struct Unit {
        log: Vec<&'static str>,
        invalidated: Vec<Group>,
    }

    /// The caller-side hook: an invalidation is recorded on the unit, exactly
    /// as a real one would rewrite the unit's fact tables.
    fn apply(unit: &mut Unit, group: Group) {
        unit.invalidated.push(group);
    }

    /// A pass that rewrites `remaining` times and then settles — enough to
    /// drive both the converging and the diverging fixpoint cases.
    struct Rewriter {
        label: &'static str,
        group: Group,
        remaining: u32,
    }

    impl ScheduledPass<Unit, (), Group> for Rewriter {
        fn invalidates(&self) -> Group {
            self.group
        }

        fn run(&mut self, unit: &mut Unit, _sink: &mut ()) -> Changed {
            unit.log.push(self.label);
            if self.remaining == 0 {
                return Changed::No;
            }
            self.remaining -= 1;
            Changed::Yes
        }
    }

    /// Runs and rewrites nothing. It logs so a caller can tell "ran and
    /// changed nothing" from "never ran" — the two an invalidation count
    /// alone cannot separate.
    fn steady(unit: &mut Unit, _sink: &mut ()) -> Changed {
        unit.log.push("b");
        Changed::No
    }

    type Entry = PipelineEntry<Unit, (), bool, Group>;

    fn entry(
        label: &'static str,
        requires: &'static [&'static str],
        pass: Box<dyn ScheduledPass<Unit, (), Group>>,
    ) -> Entry {
        PipelineEntry {
            label,
            tier: PassTier::Lower,
            requires,
            provides: &[],
            forbids: &[],
            gate: |_: &bool| true,
            pass,
        }
    }

    fn rewriter(label: &'static str, group: Group, remaining: u32) -> Box<Rewriter> {
        Box::new(Rewriter {
            label,
            group,
            remaining,
        })
    }

    fn pipeline(entries: Vec<Entry>) -> Pipeline<Unit, (), bool, Group> {
        Pipeline::try_new(entries, Box::new(apply))
            .expect("this authored test table satisfies its own declared order")
    }

    #[test]
    fn test_run_invalidates_only_the_group_of_the_pass_that_changed() {
        // "a" rewrites once, "b" never does. A driver that never invalidates
        // records nothing; one that invalidates unconditionally records both
        // groups; only the correct one records exactly ControlFlow.
        let mut p = pipeline(vec![
            entry("a", &[], rewriter("a", Group::ControlFlow, 1)),
            entry("b", &["a"], Box::new(FnPass::new(steady, Group::Ownership))),
        ]);
        let mut unit = Unit::default();
        let report = p.run(&mut unit, &mut (), &true, None);
        assert_eq!(unit.log, vec!["a", "b"]);
        assert_eq!(unit.invalidated, vec![Group::ControlFlow]);
        assert_eq!(report.invalidations(), 1);
    }

    #[test]
    fn test_run_applies_no_invalidation_when_nothing_was_rewritten() {
        let mut p = pipeline(vec![entry(
            "a",
            &[],
            Box::new(FnPass::new(steady, Group::Ownership)),
        )]);
        let mut unit = Unit::default();
        let report = p.run(&mut unit, &mut (), &true, None);
        assert!(
            unit.invalidated.is_empty(),
            "a pass that rewrote nothing must not cost an invalidation"
        );
        assert_eq!(report.invalidations(), 0);
        assert_eq!(report.passes[0].runs, 1);
        assert_eq!(report.passes[0].changed, 0);
    }

    #[test]
    fn test_run_reports_one_run_per_entry_in_declared_order() {
        let mut p = pipeline(vec![
            entry("a", &[], rewriter("a", Group::ControlFlow, 1)),
            entry("b", &["a"], rewriter("b", Group::Ownership, 0)),
        ]);
        let report = p.run(&mut Unit::default(), &mut (), &true, None);
        assert_eq!(report.rounds, 1);
        assert_eq!(
            report.passes,
            vec![
                PassRun {
                    label: "a",
                    runs: 1,
                    changed: 1
                },
                PassRun {
                    label: "b",
                    runs: 1,
                    changed: 0
                },
            ]
        );
    }

    #[test]
    fn test_run_skips_a_gated_off_pass_and_its_invalidation() {
        let mut p = pipeline(vec![PipelineEntry {
            label: "a",
            tier: PassTier::Lower,
            requires: &[],
            provides: &[],
            forbids: &[],
            gate: |on: &bool| *on,
            pass: rewriter("a", Group::ControlFlow, 8),
        }]);
        let mut unit = Unit::default();
        let off = p.run(&mut unit, &mut (), &false, None);
        assert!(unit.log.is_empty());
        assert!(
            unit.invalidated.is_empty(),
            "a gated-off pass rewrote nothing, so it destroyed nothing"
        );
        assert_eq!(off.passes[0].runs, 0);
        let on = p.run(&mut unit, &mut (), &true, None);
        assert_eq!(unit.invalidated, vec![Group::ControlFlow]);
        assert_eq!(on.passes[0].runs, 1);
    }

    #[test]
    fn test_run_to_fixpoint_settles_once_a_whole_round_rewrites_nothing() {
        // Rewrites on rounds 1 and 2, settles on round 3 — so three rounds,
        // two invalidations.
        let mut p = pipeline(vec![entry("a", &[], rewriter("a", Group::Ownership, 2))]);
        let mut unit = Unit::default();
        let report = p
            .run_to_fixpoint(&mut unit, &mut (), &true, None, 8)
            .expect("a pass that settles after two rewrites converges within eight rounds");
        assert_eq!(report.rounds, 3);
        assert_eq!(report.passes[0].runs, 3);
        assert_eq!(report.passes[0].changed, 2);
        assert_eq!(
            unit.invalidated,
            vec![Group::Ownership, Group::Ownership],
            "one invalidation per rewriting round, none for the settled one"
        );
    }

    #[test]
    fn test_run_to_fixpoint_refuses_a_pass_that_never_settles() {
        let mut p = pipeline(vec![entry(
            "a",
            &[],
            rewriter("a", Group::ControlFlow, u32::MAX),
        )]);
        let err = p
            .run_to_fixpoint(&mut Unit::default(), &mut (), &true, None, 4)
            .expect_err("a pass that rewrites every round cannot be proven settled");
        assert_eq!(
            err,
            KernelError::NotConverged {
                rounds: 4,
                budget: 4
            }
        );
    }

    #[test]
    fn test_run_to_fixpoint_refuses_a_zero_budget_rather_than_claiming_convergence() {
        let mut p = pipeline(vec![entry(
            "a",
            &[],
            Box::new(FnPass::new(steady, Group::Ownership)),
        )]);
        let err = p
            .run_to_fixpoint(&mut Unit::default(), &mut (), &true, None, 0)
            .expect_err("no round ran, so nothing was proven settled");
        assert_eq!(
            err,
            KernelError::NotConverged {
                rounds: 0,
                budget: 0
            }
        );
    }

    #[test]
    fn test_try_new_rejects_a_missing_require() {
        let bad = Pipeline::try_new(
            vec![entry("b", &["a"], rewriter("b", Group::Ownership, 0))],
            Box::new(apply),
        );
        assert_eq!(
            bad.err(),
            Some(KernelError::ScheduleMissingRequire {
                pass: "b",
                missing: "a"
            })
        );
    }

    #[test]
    fn test_try_new_rejects_a_forbidden_predecessor() {
        // The negative edge of the audit: the pass that stamps a fact must run
        // before the rewrite that erases the shape it matches on. Inverted
        // here, so the table is refused instead of silently stamping nothing.
        let bad = Pipeline::try_new(
            vec![
                entry("rewrite", &[], rewriter("rewrite", Group::ControlFlow, 0)),
                PipelineEntry {
                    label: "stamp",
                    tier: PassTier::Lower,
                    requires: &[],
                    provides: &[],
                    forbids: &["rewrite"],
                    gate: |_: &bool| true,
                    pass: rewriter("stamp", Group::Ownership, 0),
                },
            ],
            Box::new(apply),
        );
        assert_eq!(
            bad.err(),
            Some(KernelError::ScheduleForbiddenPredecessor {
                pass: "stamp",
                ran: "rewrite"
            })
        );
    }

    #[test]
    fn test_try_new_accepts_the_same_two_passes_in_the_order_the_negative_edge_demands() {
        let mut p = pipeline(vec![
            PipelineEntry {
                label: "stamp",
                tier: PassTier::Lower,
                requires: &[],
                provides: &[],
                forbids: &["rewrite"],
                gate: |_: &bool| true,
                pass: rewriter("stamp", Group::Ownership, 0),
            },
            entry("rewrite", &[], rewriter("rewrite", Group::ControlFlow, 0)),
        ]);
        let labels: Vec<&str> = p.labels().collect();
        assert_eq!(labels, vec!["stamp", "rewrite"]);
        p.run(&mut Unit::default(), &mut (), &true, None);
    }

    #[test]
    fn test_try_new_accepts_a_require_a_wrapper_provides_across_the_phase_boundary() {
        let p = pipeline(vec![
            PipelineEntry {
                label: "phase",
                tier: PassTier::Lower,
                requires: &[],
                provides: &["inner"],
                forbids: &[],
                gate: |_: &bool| true,
                pass: rewriter("phase", Group::ControlFlow, 0),
            },
            entry("after", &["inner"], rewriter("after", Group::Ownership, 0)),
        ]);
        assert_eq!(p.labels().collect::<Vec<_>>(), vec!["phase", "after"]);
    }
}
