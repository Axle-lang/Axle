//! Generic pass scheduler.
//!
//! Runs an **ordered list of passes** over a mutable unit `U`, writing
//! into a sink `S`, gated by a context `C`. It owns the mechanics every
//! semantic phase repeats — declared order, per-pass timing, conditional
//! gating, a post-run hook, and order validation — while the policy
//! (which passes, in which order, what each does) stays in the consumer.
//!
//! A pass is identified by its `&'static str` label — the label is the
//! id, so there is no parallel enum to keep in sync.
//!
//! Entry invariant: a `Schedule` only exists well-ordered.
//! [`Schedule::try_new`] is the sole constructor and rejects a table
//! whose `requires` are unmet or whose labels collide — in every build
//! profile, so a malformed schedule can never run. Passes execute in
//! the order they are declared; the scheduler never re-sorts (order is
//! authored, not inferred), keeping the intermediate unit byte-stable.
//!
//! Every entry also declares a [`PassTier`] — whether it verifies, is
//! mandatory, or is optional — and [`order::check_order`] enforces the two
//! rules stated over that axis: an optional pass never precedes a verifier, and
//! nothing mandatory `requires` an optional pass. A table that names no tier is
//! read as entirely mandatory, which is what an unclassified table is.
//!
//! Two schedulers live here, over one shared ordering algorithm
//! ([`order::check_order`]):
//!
//! - [`Schedule`] — the phase-level driver above, for passes whose
//!   results accumulate.
//! - [`pipeline::Pipeline`] — the program-level driver, for passes that
//!   **rewrite** the unit. It adds the two remaining edge kinds
//!   (`provides`, `forbids`) and, above all, applies the invalidation a
//!   pass declares through [`contract::ScheduledPass`], so a rewrite can
//!   no longer leave the facts derived from the old shape standing.

pub mod contract;
pub mod order;
pub mod pipeline;

pub use contract::{Changed, FnPass, ScheduledPass, StampPass, VerifyPass};
pub use order::{check_order, OrderError, OrderSpec, PassTier};
pub use pipeline::{ApplyInvalidation, PassRun, Pipeline, PipelineEntry, PipelineReport};

use axle_common::{timed, Profiler};

/// One scheduled pass over a unit `U`.
///
/// `run` is the work; `requires` names labels that must precede this one
/// (checked, never reordered); `gate` decides whether to run given the
/// context `C`; `on_ran` is a post-run hook — e.g. flipping an
/// "analysis ran" bit on `U` — absorbing what would otherwise be a
/// manual statement after every call. A gated-off pass is skipped
/// entirely: neither `run` nor `on_ran` fires.
pub struct PassEntry<U, S, C> {
    /// Stable label; doubles as the pass id and the timing name.
    pub label: &'static str,
    /// Labels that must appear earlier in the schedule.
    pub requires: &'static [&'static str],
    /// Run predicate over the gating context.
    pub gate: fn(&C) -> bool,
    /// The pass body: mutate `U`, write into the sink `S`.
    pub run: fn(&mut U, &mut S),
    /// Post-run hook (default: no-op via [`no_hook`]).
    pub on_ran: fn(&mut U),
}

/// A `gate` that always runs the pass.
pub fn always<C>(_ctx: &C) -> bool {
    true
}

/// An `on_ran` hook that does nothing.
pub fn no_hook<U>(_unit: &mut U) {}

/// An ordered list of passes plus the mechanics to run them.
///
/// Carries the schedule's state (the entries) in `self` and exposes a
/// single [`Schedule::run`] entry point — the "class that owns the
/// ordered work" the pipeline calls once per phase. Only constructible
/// through [`Schedule::try_new`], so every live `Schedule` satisfies its
/// declared `requires` order and has unique labels.
pub struct Schedule<U, S, C> {
    entries: Vec<PassEntry<U, S, C>>,
}

/// Watches a schedule run.
///
/// Deliberately narrow: a fingerprint the caller defines, and two events. The
/// kernel cannot know what a change to `U` is, and a richer interface would
/// have to name the caller's domain — which is exactly what R-09 keeps out of
/// here.
pub trait PassObserver<U> {
    /// A value that differs when the unit differs. What "differs" covers is the
    /// caller's choice; a coarse fingerprint under-reports change, which is the
    /// safe direction for a debugging aid.
    fn fingerprint(&self, unit: &U) -> u64;

    /// A pass ran, with the fingerprints either side of it.
    fn ran(&self, label: &'static str, before: u64, after: u64);

    /// A pass was gated out and did not run — distinct from running and
    /// changing nothing, and the two send a reader to different places.
    fn skipped(&self, label: &'static str);
}

impl<U, S, C> Schedule<U, S, C> {
    /// Build a schedule from its entries, in run order, verifying that
    /// every pass's `requires` labels appear strictly earlier and that no
    /// label is declared twice. Verification happens here — the sole
    /// constructor — so it holds in every build profile; it never
    /// reorders (order is authored, not inferred).
    ///
    /// # Errors
    /// The first violation found: [`OrderError::MissingRequire`] when a
    /// `requires` label is absent or declared later than the pass that
    /// needs it, [`OrderError::DuplicateLabel`] when a label repeats.
    pub fn try_new(entries: Vec<PassEntry<U, S, C>>) -> Result<Self, OrderError> {
        // One ordering algorithm for both schedulers: a phase-level entry
        // declares no sub-schedule contents and no negative precondition, so
        // it projects onto a spec with only its positive edges.
        check_order(
            entries
                .iter()
                .map(|e| OrderSpec::requiring(e.label, e.requires)),
        )?;
        Ok(Self { entries })
    }

    /// Run every gated pass in declared order: time it, then fire its
    /// `on_ran` hook. A gate that answers `false` skips the pass and its
    /// hook.
    pub fn run(&self, unit: &mut U, sink: &mut S, ctx: &C, prof: Option<&Profiler>) {
        self.run_observed(unit, sink, ctx, prof, None);
    }

    /// [`Self::run`], reporting each pass to an observer.
    ///
    /// The observer sees the unit **before and after** every pass, which is the
    /// one place a "did this pass change anything" answer can be had for the
    /// whole schedule at once. Per-pass instrumentation can say *why* a pass
    /// declined at a site; only this level can say *that* a pass did nothing,
    /// for every pass, without touching one of them.
    ///
    /// The kernel stays language-agnostic (R-09): it does not know what `U` is,
    /// so what "changed" means is the caller's to define. `None` is the
    /// production path and costs one `Option` test per pass.
    pub fn run_observed(
        &self,
        unit: &mut U,
        sink: &mut S,
        ctx: &C,
        prof: Option<&Profiler>,
        observer: Option<&dyn PassObserver<U>>,
    ) {
        for e in &self.entries {
            if !(e.gate)(ctx) {
                if let Some(o) = observer {
                    o.skipped(e.label);
                }
                continue;
            }
            let before = observer.map(|o| o.fingerprint(unit));
            timed(prof, e.label, 2, || (e.run)(unit, sink));
            (e.on_ran)(unit);
            if let (Some(o), Some(before)) = (observer, before) {
                o.ran(e.label, before, o.fingerprint(unit));
            }
        }
    }

    /// The pass labels in run order — the basis for an "order == chain"
    /// test that pins the sequence against accidental reordering.
    pub fn labels(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|e| e.label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Unit {
        log: Vec<&'static str>,
        ran_b: bool,
    }

    fn run_a(u: &mut Unit, _s: &mut ()) {
        u.log.push("a");
    }
    fn run_b(u: &mut Unit, _s: &mut ()) {
        u.log.push("b");
    }

    fn schedule() -> Schedule<Unit, (), ()> {
        Schedule::try_new(vec![
            PassEntry {
                label: "a",
                requires: &[],
                gate: always,
                run: run_a,
                on_ran: no_hook,
            },
            PassEntry {
                label: "b",
                requires: &["a"],
                gate: always,
                run: run_b,
                on_ran: |u: &mut Unit| u.ran_b = true,
            },
        ])
        .expect("this authored test schedule is well-ordered")
    }

    #[test]
    fn test_schedule_run_executes_in_order_and_fires_hook() {
        let mut u = Unit {
            log: Vec::new(),
            ran_b: false,
        };
        schedule().run(&mut u, &mut (), &(), None);
        assert_eq!(u.log, vec!["a", "b"]);
        assert!(u.ran_b);
    }

    #[test]
    fn test_try_new_accepts_an_empty_schedule_and_run_is_a_noop() {
        let empty: Schedule<Unit, (), ()> =
            Schedule::try_new(vec![]).expect("an empty schedule has no order to violate");
        let mut u = Unit {
            log: Vec::new(),
            ran_b: false,
        };
        empty.run(&mut u, &mut (), &(), None);
        assert!(u.log.is_empty());
        assert_eq!(empty.labels().count(), 0);
    }

    #[test]
    fn test_labels_yields_declared_order() {
        let labels: Vec<&str> = schedule().labels().collect();
        assert_eq!(labels, vec!["a", "b"]);
    }

    #[test]
    fn test_try_new_rejects_requires_declared_later() {
        let bad = Schedule::<Unit, (), ()>::try_new(vec![
            PassEntry {
                label: "b",
                requires: &["a"],
                gate: always,
                run: run_b,
                on_ran: no_hook,
            },
            PassEntry {
                label: "a",
                requires: &[],
                gate: always,
                run: run_a,
                on_ran: no_hook,
            },
        ]);
        assert!(matches!(
            bad,
            Err(OrderError::MissingRequire {
                pass: "b",
                missing: "a"
            })
        ));
    }

    #[test]
    fn test_try_new_rejects_requires_on_undeclared_label() {
        // "c" is required but never declared anywhere — distinct from the
        // "declared later" case, same rejection.
        let bad = Schedule::<Unit, (), ()>::try_new(vec![PassEntry {
            label: "a",
            requires: &["c"],
            gate: always,
            run: run_a,
            on_ran: no_hook,
        }]);
        assert!(matches!(
            bad,
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "c"
            })
        ));
    }

    #[test]
    fn test_try_new_rejects_a_pass_requiring_itself() {
        // A self-`requires` can never be satisfied: the label is not yet
        // recorded when its own requirement is checked.
        let bad = Schedule::<Unit, (), ()>::try_new(vec![PassEntry {
            label: "a",
            requires: &["a"],
            gate: always,
            run: run_a,
            on_ran: no_hook,
        }]);
        assert!(matches!(
            bad,
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "a"
            })
        ));
    }

    #[test]
    fn test_try_new_rejects_mutual_requires_cycle() {
        // "a" requires "b" and "b" requires "a": no linear order places both
        // deps earlier, so one arm necessarily reports a MissingRequire.
        let cyclic = Schedule::<Unit, (), ()>::try_new(vec![
            PassEntry {
                label: "a",
                requires: &["b"],
                gate: always,
                run: run_a,
                on_ran: no_hook,
            },
            PassEntry {
                label: "b",
                requires: &["a"],
                gate: always,
                run: run_b,
                on_ran: no_hook,
            },
        ]);
        assert!(matches!(
            cyclic,
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "b"
            })
        ));
    }

    #[test]
    fn test_try_new_rejects_duplicate_label() {
        let dup = Schedule::<Unit, (), ()>::try_new(vec![
            PassEntry {
                label: "a",
                requires: &[],
                gate: always,
                run: run_a,
                on_ran: no_hook,
            },
            PassEntry {
                label: "a",
                requires: &[],
                gate: always,
                run: run_a,
                on_ran: no_hook,
            },
        ]);
        assert!(matches!(
            dup,
            Err(OrderError::DuplicateLabel { label: "a" })
        ));
    }

    #[test]
    fn test_gate_false_skips_pass_and_its_hook() {
        let sched: Schedule<Unit, (), bool> = Schedule::try_new(vec![PassEntry {
            label: "a",
            requires: &[],
            gate: |on: &bool| *on,
            run: run_a,
            on_ran: |u: &mut Unit| u.ran_b = true,
        }])
        .expect("this authored test schedule is well-ordered");
        let mut u = Unit {
            log: Vec::new(),
            ran_b: false,
        };
        sched.run(&mut u, &mut (), &false, None);
        assert!(u.log.is_empty());
        assert!(!u.ran_b, "a gated-off pass must not fire its on_ran hook");
        sched.run(&mut u, &mut (), &true, None);
        assert_eq!(u.log, vec!["a"]);
        assert!(u.ran_b);
    }

    #[test]
    fn test_run_records_one_sample_per_executed_pass() {
        let prof = Profiler::new(None);
        let mut u = Unit {
            log: Vec::new(),
            ran_b: false,
        };
        schedule().run(&mut u, &mut (), &(), Some(&prof));
        let names: Vec<&str> = prof.samples().iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["a", "b"]);
        assert!(prof.samples().iter().all(|s| s.depth == 2));
    }
}
