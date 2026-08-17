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
pub use pipeline::{ApplyInvalidation, PassRun, Pipeline, PipelineEntry, PipelineReport};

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
