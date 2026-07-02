//! Generic pass scheduler.
//!
//! Runs an **ordered list of passes** over a mutable unit `U`, writing
//! into a sink `S`, gated by a context `C`. It owns the mechanics every
//! semantic phase repeats — declared order, per-pass timing, conditional
//! gating, a post-run hook, and an order-validity check — while the
//! policy (which passes, in which order, what each does) stays in the
//! consumer.
//!
//! A pass is identified by its `&'static str` label — the label is the
//! id, so there is no parallel enum to keep in sync.
//!
//! Entry invariant: passes run in the order they are declared; [`Schedule::run`]
//! never re-sorts. [`Schedule::validate_order`] only *checks* that each
//! pass's declared `requires` appear earlier — a debug tripwire, not a
//! topological sort, so the intermediate unit stays byte-stable.

use axle_common::{timed, Profiler};

/// One scheduled pass over a unit `U`.
///
/// `run` is the work; `requires` names labels that must precede this one
/// (checked, never reordered); `gate` decides whether to run given the
/// context `C`; `on_ran` is a post-run hook — e.g. flipping an
/// "analysis ran" bit on `U` — absorbing what would otherwise be a
/// manual statement after every call.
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
/// ordered work" the pipeline calls once per phase.
pub struct Schedule<U, S, C> {
    entries: Vec<PassEntry<U, S, C>>,
}

/// A schedule well-formedness violation surfaced by
/// [`Schedule::validate_order`].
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

impl<U, S, C> Schedule<U, S, C> {
    /// Build a schedule from its entries, in run order.
    pub fn new(entries: Vec<PassEntry<U, S, C>>) -> Self {
        Self { entries }
    }

    /// Run every gated pass in declared order: time it, then fire its
    /// `on_ran` hook. In debug builds the declared order is validated
    /// first (a mis-ordered `requires` is a schedule bug, surfaced
    /// loudly rather than silently mis-running).
    pub fn run(&self, unit: &mut U, sink: &mut S, ctx: &C, prof: Option<&Profiler>) {
        debug_assert!(
            self.validate_order().is_ok(),
            "pass schedule violates its declared `requires` order"
        );
        for e in &self.entries {
            if !(e.gate)(ctx) {
                continue;
            }
            timed(prof, e.label, 2, || (e.run)(unit, sink));
            (e.on_ran)(unit);
        }
    }

    /// Check that every pass's `requires` labels appear strictly earlier,
    /// and that no label is declared twice. Does not reorder — order is
    /// authored, not inferred.
    ///
    /// # Errors
    /// Returns the first [`OrderError`] found: an
    /// [`OrderError::DuplicateLabel`] when a label repeats, or an
    /// [`OrderError::MissingRequire`] when a `requires` label is absent or
    /// declared later than the pass that needs it.
    pub fn validate_order(&self) -> Result<(), OrderError> {
        let mut seen: Vec<&'static str> = Vec::with_capacity(self.entries.len());
        for e in &self.entries {
            for &req in e.requires {
                if !seen.contains(&req) {
                    return Err(OrderError::MissingRequire {
                        pass: e.label,
                        missing: req,
                    });
                }
            }
            // The label is the pass id; a duplicate makes `requires`
            // resolution ambiguous, so reject before recording it.
            if seen.contains(&e.label) {
                return Err(OrderError::DuplicateLabel { label: e.label });
            }
            seen.push(e.label);
        }
        Ok(())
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
        Schedule::new(vec![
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
    fn test_validate_order_accepts_satisfied_requires() {
        assert!(schedule().validate_order().is_ok());
    }

    #[test]
    fn test_validate_order_rejects_requires_declared_later() {
        let bad: Schedule<Unit, (), ()> = Schedule::new(vec![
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
        assert_eq!(
            bad.validate_order(),
            Err(OrderError::MissingRequire {
                pass: "b",
                missing: "a"
            })
        );
    }

    #[test]
    fn test_validate_order_rejects_requires_on_undeclared_label() {
        // "c" is required but never declared anywhere — distinct from the
        // "declared later" case, same rejection.
        let bad: Schedule<Unit, (), ()> = Schedule::new(vec![PassEntry {
            label: "a",
            requires: &["c"],
            gate: always,
            run: run_a,
            on_ran: no_hook,
        }]);
        assert_eq!(
            bad.validate_order(),
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "c"
            })
        );
    }

    #[test]
    fn test_validate_order_rejects_mutual_requires_cycle() {
        // "a" requires "b" and "b" requires "a": no linear order places both
        // deps earlier, so one arm necessarily reports a MissingRequire.
        let cyclic: Schedule<Unit, (), ()> = Schedule::new(vec![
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
        assert_eq!(
            cyclic.validate_order(),
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "b"
            })
        );
    }

    #[test]
    fn test_validate_order_rejects_duplicate_label() {
        let dup: Schedule<Unit, (), ()> = Schedule::new(vec![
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
        assert_eq!(
            dup.validate_order(),
            Err(OrderError::DuplicateLabel { label: "a" })
        );
    }

    #[test]
    fn test_gate_false_skips_pass() {
        let sched: Schedule<Unit, (), bool> = Schedule::new(vec![PassEntry {
            label: "a",
            requires: &[],
            gate: |on: &bool| *on,
            run: run_a,
            on_ran: no_hook,
        }]);
        let mut u = Unit {
            log: Vec::new(),
            ran_b: false,
        };
        sched.run(&mut u, &mut (), &false, None);
        assert!(u.log.is_empty());
        sched.run(&mut u, &mut (), &true, None);
        assert_eq!(u.log, vec!["a"]);
    }
}
