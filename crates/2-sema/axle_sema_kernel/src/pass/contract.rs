//! The contract a scheduled pass answers to — what it destroys, and whether
//! it did anything.
//!
//! # Role
//!
//! A pass that rewrites a unit invalidates the facts derived from the shape it
//! rewrote. Leaving that to a call the pass body makes for itself puts the
//! guarantee at the level of "the author remembered": the omission compiles,
//! passes every test, and surfaces as a stale fact honoured by a later
//! consumer — a wrong answer with no diagnostic.
//!
//! [`ScheduledPass`] moves it to the level of "the type demands it". Both
//! methods are **required**: there is no provided body, no `Default` bound on
//! the invalidation domain, and deliberately no blanket implementation over
//! `Fn` — a new pass cannot be wired into a [`super::pipeline::Pipeline`]
//! without naming what it destroys. The driver, not the pass, performs the
//! invalidation ([`super::pipeline::Pipeline::run`]), so a pass has no hand to
//! forget with.
//!
//! # Entry / exit invariants
//!
//! `invalidates()` is answered without running anything: it describes the
//! pass, not the run. It is consulted only when [`Changed::Yes`] comes back,
//! so a pass that declares a wide invalidation set costs nothing on the runs
//! where it rewrites nothing.
//!
//! # The four adapters, and which of them may skip the declaration
//!
//! A table's rows are not all the same kind of work, and forcing one shape on
//! them would mean writing a meaningless declaration for much of it.
//!
//! - [`FnPass`] — rewrites and reports a verdict, so it **declares**, and only
//!   its real rewrites invalidate. The general case.
//! - [`RewritePass`] — rewrites without a verdict (the shape most passes already
//!   have), so it **declares** and invalidates on every run.
//! - [`VerifyPass`] — reads. Its body takes `&U`, so [`Changed::No`] is a
//!   consequence of the signature rather than an author's claim, and the
//!   invalidation it would arm is unreachable.
//! - [`StampPass`] — derives facts onto the unit. It only ever adds, so its
//!   invalidation set is empty **by construction** — the adapter accepts none.
//!
//! The two that skip the declaration are not a weakening: in both, the type has
//! already answered the question the declaration exists to force. Anything that
//! both derives and rewrites is an [`FnPass`] or a [`RewritePass`], and declares.
//!
//! Language-agnostic (L0, R-09): the unit, the sink and the invalidation
//! domain are the caller's own types.

/// Whether a pass rewrote anything.
///
/// # Direction of conservativity
///
/// The two mistakes are not symmetric, and the safe one is worth stating
/// plainly because it is the one to make under doubt:
///
/// - [`Changed::Yes`] from a pass that changed nothing costs **one
///   invalidation too many** — facts are recomputed that were still valid.
///   Slower, never wrong.
/// - [`Changed::No`] from a pass that changed something leaves the facts
///   derived from the old shape stamped on the new one. A consumer then reads
///   a fact about a program that no longer exists: a **miscompile**, with no
///   diagnostic, surfacing wherever that fact was trusted.
///
/// A pass that cannot cheaply tell whether it rewrote anything answers
/// `Yes`.
///
/// This is an enum and not a `bool` on purpose (CONV-015): at a call site
/// `Changed::No` reads, `false` does not.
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
    /// This is the only combinator, and it leans the safe way — the aggregate
    /// of anything and [`Changed::Yes`] is `Yes`. There is deliberately no
    /// `and`: a rule that could turn a `Yes` back into a `No` is the
    /// miscompile direction described on this type.
    pub fn or(self, other: Changed) -> Changed {
        // Enumerated rather than wildcarded: the safe direction is a property
        // of every pair, so every pair is written down.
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
/// Generic over the caller's unit `U`, its error/result sink `S`, and its
/// invalidation domain `Inv` — this crate knows nothing about any of the
/// three.
///
/// # Why both methods are required
///
/// A provided `invalidates()` (or an `Inv: Default` the driver could fall back
/// on) would rebuild exactly the defect this trait exists to close: the
/// declaration would be *encouraged* rather than *demanded*, and the pass that
/// forgets is the one that most needed to answer.
pub trait ScheduledPass<U, S, Inv> {
    /// What this pass destroys **when it reports [`Changed::Yes`]**.
    ///
    /// Answered from the pass's description of itself, never from the run: it
    /// is the set of facts that could not survive this rewrite, not the set
    /// this particular execution happened to touch. Over-declaring is the safe
    /// direction (see [`Changed`]).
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
/// The adapter for a pass whose body is already a free function and which
/// carries no state of its own. It does **not** weaken the contract: the
/// invalidation is a required constructor argument, so wiring a function in
/// without naming what it destroys does not compile either. What it removes is
/// the boilerplate of a unit struct per pass, not the declaration.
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
        // Cloned rather than moved: the declaration is answered once per
        // changed run, and the pass keeps it for the next round.
        self.invalidates.clone()
    }

    fn run(&mut self, unit: &mut U, sink: &mut S) -> Changed {
        (self.run)(unit, sink)
    }
}

/// A [`ScheduledPass`] that **rewrites** the unit and reports nothing.
///
/// The shape most rewriting passes already have: a body that takes `&mut U` and
/// returns nothing, so it cannot tell the driver whether it changed anything. It
/// therefore answers [`Changed::Yes`] — the conservative direction named on
/// [`Changed`]: one invalidation too many costs a recomputation, while a `No`
/// from a pass that did rewrite leaves stale facts stamped on the new shape.
///
/// It declares, like [`FnPass`] and unlike the other two adapters: it holds a
/// `&mut U` and reports no verdict, so nothing but the declaration bounds what
/// it may have destroyed. A pass that *can* cheaply tell is an [`FnPass`], and
/// then only its real rewrites invalidate.
pub struct RewritePass<U, S, Inv> {
    run: fn(&mut U),
    invalidates: Inv,
    /// `PhantomData` over the sink, which this adapter's body never touches.
    sink: std::marker::PhantomData<fn(&mut S)>,
}

impl<U, S, Inv> RewritePass<U, S, Inv> {
    /// Wire `run` as a rewriting pass that destroys `invalidates` on every run.
    pub fn new(run: fn(&mut U), invalidates: Inv) -> Self {
        Self {
            run,
            invalidates,
            sink: std::marker::PhantomData,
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
/// The one adapter that does not take an invalidation, and the reason is the
/// signature: `run` receives `&U`. A pass that cannot reach a `&mut U` cannot
/// have rewritten anything, so [`Changed::No`] here is not a claim the author
/// made and could get wrong — it is a consequence of the type, and the
/// invalidation it would arm is unreachable. Compare [`FnPass`], which takes
/// `&mut U` and must therefore declare.
///
/// `Inv: Default` supplies the value the trait's signature demands and the
/// driver never consults (it is read only on a [`Changed::Yes`]). That is the
/// whole of the exception to "a pass must name what it destroys": it applies
/// exactly where the type has already answered.
pub struct VerifyPass<U, S, Inv> {
    run: fn(&U, &mut S),
    /// `PhantomData` over the invalidation domain: this adapter names no
    /// invalidation, but the trait it implements is generic over one.
    invalidation: std::marker::PhantomData<fn() -> Inv>,
}

impl<U, S, Inv> VerifyPass<U, S, Inv> {
    /// Wire a read-only check as a pass.
    pub fn new(run: fn(&U, &mut S)) -> Self {
        Self {
            run,
            invalidation: std::marker::PhantomData,
        }
    }
}

impl<U, S, Inv: Default> ScheduledPass<U, S, Inv> for VerifyPass<U, S, Inv> {
    fn invalidates(&self) -> Inv {
        Inv::default()
    }

    fn run(&mut self, unit: &mut U, sink: &mut S) -> Changed {
        // The reborrow is where the guarantee is cashed: the body is handed a
        // shared reference, so the `&mut U` the trait requires goes no further
        // than this line.
        (self.run)(unit, sink);
        Changed::No
    }
}

/// A [`ScheduledPass`] that **derives** facts onto the unit: it writes, but only
/// ever adds, so there is nothing it could invalidate.
///
/// Takes no invalidation for that reason, and answers [`Changed::No`] as a
/// consequence rather than a claim: with an empty invalidation set by
/// construction, `No` invalidates exactly as much as `Yes` would — nothing —
/// while `Yes` would keep [`Pipeline::run_to_fixpoint`](super::Pipeline::run_to_fixpoint)
/// from ever converging on a table that holds one of these. Where a pass both
/// derives and rewrites, it is a [`FnPass`] and it declares.
///
/// The sink is untouched: a derivation that has something to *report* is a
/// [`FnPass`] over the same sink as everything else.
pub struct StampPass<U, S, Inv> {
    run: fn(&mut U),
    /// `PhantomData` over the sink and the invalidation domain, neither of which
    /// this adapter names.
    unused: std::marker::PhantomData<fn(&mut S) -> Inv>,
}

impl<U, S, Inv> StampPass<U, S, Inv> {
    /// Wire a fact-deriving pass.
    pub fn new(run: fn(&mut U)) -> Self {
        Self {
            run,
            unused: std::marker::PhantomData,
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
        // (nothing) while stopping `run_to_fixpoint` from ever settling.
        assert_eq!(pass.run(&mut unit, &mut Vec::new()), Changed::No);
        assert_eq!(unit, 1);
        assert!(ScheduledPass::<u32, Vec<u32>, Vec<&'static str>>::invalidates(&pass).is_empty());
    }
}
