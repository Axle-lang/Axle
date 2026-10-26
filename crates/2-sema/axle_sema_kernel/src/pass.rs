//! Generic pass scheduler.
//!
//! Runs an **ordered list of passes** over a mutable unit `U`, writing into a
//! sink `S`, gated by a context `C`. It owns the mechanics every semantic phase
//! repeats — declared order, per-pass timing, conditional gating, a post-run
//! hook, an observer, and order validation — while the policy (which passes, in
//! which order, what each does) stays in the consumer.
//!
//! A pass is identified by its `&'static str` label — the label is the id, so
//! there is no parallel enum to keep in sync.
//!
//! One driver, [`pipeline::Pipeline`]. Entry invariant: a `Pipeline` only exists
//! well-ordered. [`Pipeline::try_new`](pipeline::Pipeline::try_new) is the sole
//! constructor and rejects a table whose edges are unmet or whose labels collide
//! — in every build profile, so a malformed table can never run. Passes execute
//! in the order they are declared; the driver never re-sorts (order is authored,
//! not inferred), keeping the intermediate unit byte-stable.
//!
//! Every entry declares a [`PassTier`] — whether it verifies, is mandatory, or
//! is optional — and [`order::check_order`] enforces the two rules stated over
//! that axis: an optional pass never precedes a verifier, and nothing mandatory
//! `requires` an optional pass.
//!
//! A pass that rewrites the unit declares what that destroys
//! ([`contract::ScheduledPass::invalidates`]) and the driver applies it, so a
//! rewrite cannot leave the facts derived from the old shape standing.

pub mod contract;
pub mod order;
pub mod pipeline;

pub use contract::{Changed, FnPass, RewritePass, ScheduledPass, StampPass, VerifyPass};
pub use order::{check_order, OrderError, OrderSpec, PassTier};
pub use pipeline::{ApplyInvalidation, Drive, Pipeline, PipelineEntry};

/// A `gate` that always runs the pass.
pub fn always<C, S>(_ctx: &C, _sink: &S) -> bool {
    true
}

/// An `on_ran` hook that does nothing.
pub fn no_hook<U>(_unit: &mut U) {}

/// Watches a table run.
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A unit whose fingerprint a coarse observer can be made to miss.
    #[derive(Debug, Default)]
    struct Unit {
        ran: Vec<&'static str>,
        version: u64,
    }

    /// Two invalidation groups, so "something was invalidated" and "this was
    /// invalidated" stay separable.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Group;

    fn apply(_unit: &mut Unit, _group: Group) {}

    /// A pass that rewrites the unit `remaining` times, then settles.
    struct Bump {
        label: &'static str,
        remaining: u32,
    }

    impl ScheduledPass<Unit, (), Group> for Bump {
        fn invalidates(&self) -> Group {
            Group
        }

        fn run(&mut self, unit: &mut Unit, _sink: &mut ()) -> Changed {
            unit.ran.push(self.label);
            if self.remaining == 0 {
                return Changed::No;
            }
            self.remaining -= 1;
            unit.version += 1;
            Changed::Yes
        }
    }

    type Entry = PipelineEntry<Unit, (), bool, Group>;

    fn entry(label: &'static str, gate: fn(&bool, &()) -> bool, remaining: u32) -> Entry {
        PipelineEntry {
            label,
            tier: PassTier::Lower,
            requires: &[],
            provides: &[],
            forbids: &[],
            gate,
            pass: Box::new(Bump { label, remaining }),
            on_ran: no_hook,
        }
    }

    /// Records what it was told, so a test can assert on the *sequence* of
    /// events rather than on a count that cannot tell a skip from a no-op.
    #[derive(Default)]
    struct Recorder {
        fingerprints: RefCell<Vec<u64>>,
        events: RefCell<Vec<String>>,
        coarse: bool,
    }

    impl PassObserver<Unit> for Recorder {
        fn fingerprint(&self, unit: &Unit) -> u64 {
            let fp = if self.coarse { 0 } else { unit.version };
            self.fingerprints.borrow_mut().push(fp);
            fp
        }

        fn ran(&self, label: &'static str, before: u64, after: u64) {
            self.events
                .borrow_mut()
                .push(format!("ran {label} {before}->{after}"));
        }

        fn skipped(&self, label: &'static str) {
            self.events.borrow_mut().push(format!("skipped {label}"));
        }
    }

    #[test]
    fn test_always_admits_every_context_and_sink_it_is_handed() {
        // The default gate. A `false` anywhere in it would silently drop a
        // mandatory pass from every table that uses it, and the unit would come
        // out un-lowered with nothing reported.
        assert!(always(&(), &()));
        assert!(always(&false, &"anything"));
        assert!(always(&0u8, &Vec::<u32>::new()));
    }

    #[test]
    fn test_no_hook_leaves_the_unit_exactly_as_it_found_it() {
        // The identity `on_ran`. A hook that touched the unit would fire on
        // every row that declined to declare one — the widest possible blast
        // radius for the smallest possible function.
        let mut unit = Unit {
            ran: vec!["a"],
            version: 7,
        };
        no_hook(&mut unit);
        assert_eq!(unit.ran, vec!["a"]);
        assert_eq!(unit.version, 7);
    }

    #[test]
    fn test_always_as_a_gate_runs_every_row_of_a_table() {
        let mut pipe = Pipeline::try_new(
            vec![entry("a", always, 1), entry("b", always, 0)],
            Box::new(apply),
        )
        .expect("a two-row table with no edges is well ordered");
        let mut unit = Unit::default();
        pipe.run(&mut unit, &mut (), &true, None);
        assert_eq!(unit.ran, vec!["a", "b"]);
    }

    #[test]
    fn test_an_observer_tells_a_gated_off_pass_apart_from_one_that_changed_nothing() {
        // The distinction the trait exists for. A single "did not change"
        // signal collapses two answers that send a reader to different places:
        // the gate was false (look at the gating context) versus the pass ran
        // and found nothing to do (look at the unit).
        let mut pipe = Pipeline::try_new(
            vec![
                entry("changer", always, 1),
                entry("noop", always, 0),
                entry("gated", |ctx: &bool, _: &()| *ctx, 1),
            ],
            Box::new(apply),
        )
        .expect("a three-row table with no edges is well ordered");
        let mut unit = Unit::default();
        let obs = Recorder::default();
        pipe.run_observed(
            &mut unit,
            Drive {
                sink: &mut (),
                ctx: &false,
                prof: None,
                observer: Some(&obs),
            },
        );
        assert_eq!(
            *obs.events.borrow(),
            vec![
                "ran changer 0->1".to_string(),
                "ran noop 1->1".to_string(),
                "skipped gated".to_string(),
            ]
        );
        assert_eq!(unit.ran, vec!["changer", "noop"], "a gated row never runs");
    }

    #[test]
    fn test_a_coarse_fingerprint_under_reports_change_without_altering_what_ran() {
        // The trait's stated safe direction, held to: an observer that cannot
        // tell two units apart reports `before == after` on a pass that did
        // rewrite — and the pipeline's own accounting is unaffected, because
        // the fingerprint is a debugging aid and never an input to the drive.
        let entries = || vec![entry("a", always, 1), entry("b", always, 0)];
        let mut sharp = Pipeline::try_new(entries(), Box::new(apply)).expect("well ordered");
        let mut blunt = Pipeline::try_new(entries(), Box::new(apply)).expect("well ordered");

        let mut u1 = Unit::default();
        let obs1 = Recorder::default();
        sharp.run_observed(
            &mut u1,
            Drive {
                sink: &mut (),
                ctx: &true,
                prof: None,
                observer: Some(&obs1),
            },
        );

        let mut u2 = Unit::default();
        let obs2 = Recorder {
            coarse: true,
            ..Default::default()
        };
        blunt.run_observed(
            &mut u2,
            Drive {
                sink: &mut (),
                ctx: &true,
                prof: None,
                observer: Some(&obs2),
            },
        );

        // The drive does not depend on the observer: what the pipeline recorded
        // about the two units is identical whatever the fingerprints said.
        assert_eq!(u1.ran, u2.ran);
        assert_eq!(u1.version, u2.version);
        assert!(
            obs1.events.borrow().contains(&"ran a 0->1".to_string()),
            "a sharp fingerprint sees the rewrite: {:?}",
            obs1.events.borrow()
        );
        assert!(
            obs2.events.borrow().contains(&"ran a 0->0".to_string()),
            "a coarse fingerprint under-reports it: {:?}",
            obs2.events.borrow()
        );
        assert!(
            obs2.fingerprints.borrow().iter().all(|&f| f == 0),
            "the coarse observer answered its own fingerprint"
        );
    }

    #[test]
    fn test_a_table_with_no_observer_asks_for_no_fingerprint_at_all() {
        // The observer is optional and must stay free when absent: computing a
        // fingerprint of the whole unit twice per row is not something a
        // release build should pay for because a debugging hook exists.
        let mut pipe =
            Pipeline::try_new(vec![entry("a", always, 3)], Box::new(apply)).expect("well ordered");
        let mut unit = Unit::default();
        let obs = Recorder::default();
        pipe.run_observed(
            &mut unit,
            Drive {
                sink: &mut (),
                ctx: &true,
                prof: None,
                observer: None,
            },
        );
        assert!(obs.fingerprints.borrow().is_empty());
        assert!(obs.events.borrow().is_empty());
        assert_eq!(unit.version, 1, "the pass still ran without an observer");
    }
}
