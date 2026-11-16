//! The contract a scheduled pass answers to — what it destroys, and whether
//! it did anything.
//!
//! # Role
//!
//! A pass that rewrites a unit invalidates the facts derived from the shape it
//! rewrote. Leaving that to a call the pass body makes puts the guarantee at "the
//! author remembered": the omission compiles, passes every test, and surfaces as
//! a stale fact a later consumer honours.
//!
//! [`ScheduledPass`] moves it to "the type demands it". Both methods are
//! **required**: no provided body, no `Default` bound on the invalidation domain,
//! no blanket implementation over `Fn`, so a pass cannot be wired into a
//! [`super::pipeline::Pipeline`] without naming what it destroys. The driver, not
//! the pass, performs the invalidation ([`super::pipeline::Pipeline::run`]).
//!
//! # Entry / exit invariants
//!
//! `invalidates()` describes the pass, not the run, and is consulted only on
//! [`Changed::Yes`], so a wide set costs nothing where nothing is rewritten.
//!
//! # The four adapters, and which may skip the declaration
//!
//! - [`FnPass`] — rewrites and reports a verdict; **declares**, and only real
//!   rewrites invalidate. The general case.
//! - [`RewritePass`] — rewrites without a verdict; **declares** and invalidates on
//!   every run.
//! - [`VerifyPass`] — reads. Its body takes `&U`, so [`Changed::No`] follows from
//!   the signature and the invalidation is unreachable.
//! - [`StampPass`] — derives facts onto the unit. It only adds, so its set is empty
//!   **by construction**.
//!
//! The two that skip the declaration are no weakening: the type has already
//! answered. Anything that both derives and rewrites is an [`FnPass`] or a
//! [`RewritePass`], and declares.
//!
//! Language-agnostic (L0, R-09): the unit, the sink and the invalidation
//! domain are the caller's own types.

use std::marker::PhantomData;

/// Whether a pass rewrote anything.
///
/// # Direction of conservativity
///
/// The mistakes are asymmetric, and the safe one is the one to make under doubt:
///
/// - [`Changed::Yes`] from a pass that changed nothing costs one invalidation too
///   many: slower, never wrong.
/// - [`Changed::No`] from a pass that changed something leaves facts derived from
///   the old shape stamped on the new one: a **miscompile** with no diagnostic.
///
/// A pass that cannot cheaply tell answers `Yes`. An enum, not a `bool`, so a call
/// site reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a discarded Changed is an invalidation that never happens"]
pub enum Changed {
    /// The pass rewrote the unit; its declared invalidation applies.
    Yes,
    /// The pass left the unit as it found it; nothing is invalidated.
    No,
}

impl Changed {
    /// The verdict of a step that aggregates several sub-steps: changed if any
    /// of them changed.
    ///
    /// The only combinator, and it leans the safe way: anything with
    /// [`Changed::Yes`] is `Yes`. There is no `and`, since turning a `Yes` back
    /// into a `No` is the miscompile direction.
    pub fn or(self, other: Changed) -> Changed {
        // Enumerated: the safe direction is a property of every pair.
        match (self, other) {
            (Changed::No, Changed::No) => Changed::No,
            (Changed::No, Changed::Yes)
            | (Changed::Yes, Changed::No)
            | (Changed::Yes, Changed::Yes) => Changed::Yes,
        }
    }
}

/// One pass that a [`super::pipeline::Pipeline`] can drive: it declares what
/// it destroys, and it reports whether it destroyed anything.
///
/// Generic over the caller's unit `U`, sink `S` and invalidation domain `Inv`.
///
/// # Why both methods are required
///
/// A provided `invalidates()` (or a driver fallback on `Inv: Default`) would
/// *encourage* the declaration rather than demand it, and the pass that forgets
/// is the one that most needed to answer.
pub trait ScheduledPass<U, S, Inv> {
    /// What this pass destroys **when it reports [`Changed::Yes`]**.
    ///
    /// The facts that could not survive this rewrite, not the set this execution
    /// touched. Over-declaring is the safe direction (see [`Changed`]).
    fn invalidates(&self) -> Inv;

    /// Run the pass over `unit`, reporting results into `sink`.
    ///
    /// The returned [`Changed`] is what arms the invalidation; the pass never
    /// applies it itself.
    fn run(&mut self, unit: &mut U, sink: &mut S) -> Changed;
}

/// A [`ScheduledPass`] built from a plain function plus the invalidation it
/// declares.
///
/// For a stateless free-function body. The contract holds: the invalidation is a
/// required constructor argument. It removes only the unit struct per pass.
pub struct FnPass<U, S, Inv> {
    run: fn(&mut U, &mut S) -> Changed,
    invalidates: Inv,
}

impl<U, S, Inv> FnPass<U, S, Inv> {
    /// Wire `run` as a pass that destroys `invalidates` whenever it answers
    /// [`Changed::Yes`].
    pub fn new(run: fn(&mut U, &mut S) -> Changed, invalidates: Inv) -> Self {
        Self { run, invalidates }
    }
}

impl<U, S, Inv: Clone> ScheduledPass<U, S, Inv> for FnPass<U, S, Inv> {
    fn invalidates(&self) -> Inv {
        // Cloned: answered once per changed run, kept for the next round.
        self.invalidates.clone()
    }

    fn run(&mut self, unit: &mut U, sink: &mut S) -> Changed {
        (self.run)(unit, sink)
    }
}

/// A [`ScheduledPass`] that **rewrites** the unit and reports nothing.
///
/// A body taking `&mut U` and returning nothing cannot say whether it changed
/// anything, so it answers [`Changed::Yes`], the conservative direction.
///
/// It declares, like [`FnPass`]: with `&mut U` and no verdict, only the
/// declaration bounds what it may have destroyed. A pass that *can* cheaply tell
/// is an [`FnPass`].
pub struct RewritePass<U, S, Inv> {
    run: fn(&mut U),
    invalidates: Inv,
    /// [`PhantomData`] over the sink, which this adapter's body never touches.
    sink: PhantomData<fn(&mut S)>,
}

impl<U, S, Inv> RewritePass<U, S, Inv> {
    /// Wire `run` as a rewriting pass that destroys `invalidates` on every run.
    pub fn new(run: fn(&mut U), invalidates: Inv) -> Self {
        Self {
            run,
            invalidates,
            sink: PhantomData,
        }
    }
}

impl<U, S, Inv: Clone> ScheduledPass<U, S, Inv> for RewritePass<U, S, Inv> {
    fn invalidates(&self) -> Inv {
        self.invalidates.clone()
    }

    fn run(&mut self, unit: &mut U, _sink: &mut S) -> Changed {
        (self.run)(unit);
        Changed::Yes
    }
}

/// A [`ScheduledPass`] that only **reads** the unit, reporting into the sink.
///
/// Takes no invalidation because `run` receives `&U`: a pass that cannot reach
/// a `&mut U` cannot have rewritten anything, so [`Changed::No`] is a
/// consequence of the type.
///
/// `Inv: Default` supplies the value the trait demands and the driver
/// never reads (only on [`Changed::Yes`]).
pub struct VerifyPass<U, S, Inv> {
    run: fn(&U, &mut S),
    /// [`PhantomData`] over the invalidation domain: this adapter names no
    /// invalidation, but the trait it implements is generic over one.
    invalidation: PhantomData<fn() -> Inv>,
}

impl<U, S, Inv> VerifyPass<U, S, Inv> {
    /// Wire a read-only check as a pass.
    pub fn new(run: fn(&U, &mut S)) -> Self {
        Self {
            run,
            invalidation: PhantomData,
        }
    }
}

impl<U, S, Inv: Default> ScheduledPass<U, S, Inv> for VerifyPass<U, S, Inv> {
    fn invalidates(&self) -> Inv {
        Inv::default()
    }

    fn run(&mut self, unit: &mut U, sink: &mut S) -> Changed {
        // The body gets a shared reference; the trait's `&mut U` goes no further.
        (self.run)(unit, sink);
        Changed::No
    }
}

/// A [`ScheduledPass`] that **derives** facts onto the unit: it writes, but only
/// ever adds, so there is nothing it could invalidate.
///
/// Takes no invalidation and answers [`Changed::No`]: with an empty set by
/// construction, `No` invalidates as much as `Yes` would, nothing. A pass that
/// both derives and rewrites, or has something to *report*, is a [`FnPass`].
pub struct StampPass<U, S, Inv> {
    run: fn(&mut U),
    /// [`PhantomData`] over the sink and the invalidation domain, neither of
    /// which this adapter names.
    unused: PhantomData<fn(&mut S) -> Inv>,
}

impl<U, S, Inv> StampPass<U, S, Inv> {
    /// Wire a fact-deriving pass.
    pub fn new(run: fn(&mut U)) -> Self {
        Self {
            run,
            unused: PhantomData,
        }
    }
}

impl<U, S, Inv: Default> ScheduledPass<U, S, Inv> for StampPass<U, S, Inv> {
    fn invalidates(&self) -> Inv {
        Inv::default()
    }

    fn run(&mut self, unit: &mut U, _sink: &mut S) -> Changed {
        (self.run)(unit);
        Changed::No
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_changed_or_is_yes_when_either_side_changed() {
        assert_eq!(Changed::No.or(Changed::No), Changed::No);
        assert_eq!(Changed::No.or(Changed::Yes), Changed::Yes);
        assert_eq!(Changed::Yes.or(Changed::No), Changed::Yes);
        assert_eq!(Changed::Yes.or(Changed::Yes), Changed::Yes);
    }

    #[test]
    fn test_fn_pass_reports_the_declared_invalidation_and_runs_the_body() {
        fn body(unit: &mut u32, sink: &mut Vec<&'static str>) -> Changed {
            *unit += 1;
            sink.push("ran");
            Changed::Yes
        }
        let mut pass = FnPass::new(body, "control-flow");
        let mut unit = 0u32;
        let mut sink = Vec::new();
        assert_eq!(pass.invalidates(), "control-flow");
        assert_eq!(pass.run(&mut unit, &mut sink), Changed::Yes);
        assert_eq!(unit, 1);
        assert_eq!(sink, vec!["ran"]);
        // The declaration survives the run: it describes the pass, not the
        // execution.
        assert_eq!(pass.invalidates(), "control-flow");
    }

    #[test]
    fn test_fn_pass_that_rewrites_nothing_still_declares_what_it_would_destroy() {
        fn body(_unit: &mut u32, _sink: &mut Vec<&'static str>) -> Changed {
            Changed::No
        }
        let mut pass = FnPass::new(body, "ownership");
        assert_eq!(pass.run(&mut 0, &mut Vec::new()), Changed::No);
        assert_eq!(pass.invalidates(), "ownership");
    }

    #[test]
    fn test_verify_pass_reports_into_the_sink_and_answers_unchanged() {
        fn body(unit: &u32, sink: &mut Vec<u32>) {
            sink.push(*unit);
        }
        let mut pass: VerifyPass<u32, Vec<u32>, Vec<&'static str>> = VerifyPass::new(body);
        let mut unit = 7u32;
        let mut sink = Vec::new();
        assert_eq!(pass.run(&mut unit, &mut sink), Changed::No);
        assert_eq!(sink, vec![7]);
        // The unit is what it was: the body never had a `&mut` to it. This is
        // the assertion the `Changed::No` above rests on, so it is written down
        // rather than assumed from the signature.
        assert_eq!(unit, 7);
    }

    #[test]
    fn test_verify_pass_declares_the_empty_invalidation_it_can_never_arm() {
        fn body(_unit: &u32, _sink: &mut Vec<u32>) {}
        let pass: VerifyPass<u32, Vec<u32>, Vec<&'static str>> = VerifyPass::new(body);
        assert!(ScheduledPass::<u32, Vec<u32>, Vec<&'static str>>::invalidates(&pass).is_empty());
    }

    #[test]
    fn test_stamp_pass_writes_the_unit_and_still_lets_a_fixpoint_converge() {
        fn body(unit: &mut u32) {
            *unit += 1;
        }
        let mut pass: StampPass<u32, Vec<u32>, Vec<&'static str>> = StampPass::new(body);
        let mut unit = 0u32;
        // It writes — and answers `No` anyway. Sound only because the adapter
        // accepts no invalidation, so `Yes` would clear exactly as much
        // (nothing).
        assert_eq!(pass.run(&mut unit, &mut Vec::new()), Changed::No);
        assert_eq!(unit, 1);
        assert!(ScheduledPass::<u32, Vec<u32>, Vec<&'static str>>::invalidates(&pass).is_empty());
    }

    #[test]
    fn test_rewrite_pass_answers_yes_even_when_its_body_changes_nothing() {
        fn body(_unit: &mut u32) {}
        let mut pass: RewritePass<u32, Vec<u32>, &'static str> =
            RewritePass::new(body, "ownership");
        assert_eq!(
            pass.run(&mut 0, &mut Vec::new()),
            Changed::Yes,
            "a body with no verdict is taken as a rewrite"
        );
    }

    #[test]
    fn test_rewrite_pass_runs_its_body_on_every_call_and_keeps_its_declaration() {
        fn body(unit: &mut u32) {
            *unit += 1;
        }
        let mut pass: RewritePass<u32, Vec<u32>, &'static str> =
            RewritePass::new(body, "ownership");
        let mut unit = 0u32;
        assert_eq!(pass.run(&mut unit, &mut Vec::new()), Changed::Yes);
        assert_eq!(pass.run(&mut unit, &mut Vec::new()), Changed::Yes);
        assert_eq!(unit, 2, "the body was entered on each run");
        assert_eq!(pass.invalidates(), "ownership");
    }

    #[test]
    fn test_changed_or_is_associative_and_yes_absorbs_every_triple() {
        let both = [Changed::No, Changed::Yes];
        for a in both {
            for b in both {
                for c in both {
                    assert_eq!(a.or(b).or(c), a.or(b.or(c)), "{a:?} {b:?} {c:?}");
                    let any_yes = [a, b, c].contains(&Changed::Yes);
                    let expected = if any_yes { Changed::Yes } else { Changed::No };
                    assert_eq!(a.or(b).or(c), expected, "{a:?} {b:?} {c:?}");
                }
            }
        }
    }
}
