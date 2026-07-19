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

use axle_common::{timed, Profiler};
use std::collections::HashSet;
use std::fmt;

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

/// A schedule well-formedness violation rejected by
/// [`Schedule::try_new`].
#[derive(Debug, PartialEq, Eq)]
pub enum OrderError {
    /// `pass` declares a `requires` on `missing`, but `missing` does not
    /// appear earlier in the schedule (absent, or declared later).
    MissingRequire {
        /// The pass whose `requires` is unmet.
        pass: &'static str,
        /// The required label that is absent (or declared later).
        missing: &'static str,
    },
    /// Two entries share `label`. The label is the pass id, so a duplicate
    /// makes any `requires` on it ambiguous — a later pass's dependency
    /// could be "satisfied" by the wrong homonym. Rejected outright.
    DuplicateLabel {
        /// The label that appears more than once.
        label: &'static str,
    },
}

impl fmt::Display for OrderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OrderError::MissingRequire { pass, missing } => write!(
                f,
                "pass `{pass}` requires `{missing}`, which does not run earlier in the schedule"
            ),
            OrderError::DuplicateLabel { label } => {
                write!(f, "pass label `{label}` is declared more than once")
            }
        }
    }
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
        let mut seen: HashSet<&'static str> = HashSet::with_capacity(entries.len());
        for e in &entries {
            for &req in e.requires {
                if !seen.contains(req) {
                    return Err(OrderError::MissingRequire {
                        pass: e.label,
                        missing: req,
                    });
                }
            }
            // The label is the pass id; a duplicate makes `requires`
            // resolution ambiguous, so reject before recording it.
            if !seen.insert(e.label) {
                return Err(OrderError::DuplicateLabel { label: e.label });
            }
        }
        Ok(Self { entries })
    }

    /// Run every gated pass in declared order: time it, then fire its
    /// `on_ran` hook. A gate that answers `false` skips the pass and its
    /// hook.
    pub fn run(&self, unit: &mut U, sink: &mut S, ctx: &C, prof: Option<&Profiler>) {
        for e in &self.entries {
            if !(e.gate)(ctx) {
                continue;
            }
            timed(prof, e.label, 2, || (e.run)(unit, sink));
            (e.on_ran)(unit);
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

    #[test]
    fn test_order_error_display_names_the_labels() {
        let missing = OrderError::MissingRequire {
            pass: "b",
            missing: "a",
        };
        let dup = OrderError::DuplicateLabel { label: "a" };
        assert!(missing.to_string().contains("`b`"));
        assert!(missing.to_string().contains("`a`"));
        assert!(dup.to_string().contains("`a`"));
    }
}
