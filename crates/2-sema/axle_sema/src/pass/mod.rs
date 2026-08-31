//! The Axle half of [`axle_sema_kernel::pass`] — what the driver needs that the
//! kernel cannot supply.
//!
//! The kernel owns the mechanism: declared order, `requires` / `provides` /
//! `forbids` and tier validation, per-row timing, gating, driver-applied
//! invalidation, the fixpoint budget. Three things it deliberately does not own,
//! because they are this language's and not the scheduler's — and all three are
//! read by the schedule tables rather than owned by any one of them
//! ([`hir_analyses::schedule`](crate::hir_analyses::schedule),
//! [`hir_builder::pipeline`](crate::hir_builder::pipeline)'s
//! `checks_schedule`, [`hir_passes::transforms_schedule`](crate::hir_passes::transforms_schedule)):
//!
//! - [`facts`] — *which facts exist*, so a row can declare what its rewrite
//!   destroys and the driver can clear it.
//! - [`report`] — the sink turning a schedule that cannot run as asked into a
//!   diagnostic. Two shapes, neither with a source position to point at: a
//!   malformed pass table (an authoring bug) and a refused request to leave out
//!   a mandatory transform (a caller bug, from the `AnalyzeOptions` surface).
//! - [`watch`] — the observer at the single loop that drives every pass,
//!   reporting for each whether it ran and whether the program came out
//!   different.
//!
//! # Why this is not part of the shared fact layer
//!
//! [`axle_hir_facts`] holds derivations over the HIR: a question *about a
//! program*, with exactly one answer, because two passes answering it apart is a
//! double free or an unguarded access. Nothing here derives anything from a
//! program. [`facts::FactSet`] names what a rewrite **spoils**, [`report`]
//! renders a refusal, [`watch`] observes the driver. They are the schedule's
//! vocabulary, and a schedule is a property of a compilation run rather than of
//! the program it compiles.
//!
//! The distinction is not academic: [`facts`] would compile inside that crate
//! without a single edit — its only import is `axle_hir::HirProgram` — and would
//! sit there under a membership rule that does not describe it. Mechanical
//! feasibility is not membership.

pub(crate) mod facts;
pub(crate) mod report;
pub(crate) mod watch;
