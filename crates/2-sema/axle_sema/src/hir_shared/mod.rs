//! Shared foundation for the post-lowering sema passes — the floor the
//! analyses (`hir_analyses`), transforms (`hir_passes`), and checks
//! (`hir_checks`) stand on *before* they reach the language-agnostic L0
//! scheduler (`axle_sema_kernel`).
//!
//! The lowering half of sema has a mature carrier
//! (`hir_builder::ctx::LowerCtx` / `FunctionCtx` / `tables::IdTable`); this
//! module is the pass half's counterpart. Without it, safety-critical facts
//! — most dangerously "does this callee retain / consume its argument" —
//! get re-derived independently per pass, a silent drift channel. It holds
//! the single source each pass reads down into instead of cloning sideways.
//!
//! Modules:
//! - [`ownership_facts`] — [`ownership_facts::OwnershipFacts`]: the one
//!   call-target → `FunctionId` resolver + per-parameter `own` ownership
//!   table, built once from the program.
//! - [`param_capture`] — [`param_capture::captured_params`]: the one
//!   escape / capture walk, read by the `Consumes`/`Borrows` refcount
//!   convention (check phase) and the `readonly`/`writeonly`/`nocapture`
//!   ABI-attribute stamp (analyses phase).
//! - [`local_writes`] — [`local_writes::written_locals`]: the one
//!   which-locals-does-this-body-write scan, read by the immutable-`let` fold
//!   and by the length-source completion, both of which are unsound over a
//!   local the body re-binds.
//! - [`string_facts`] — the shared owned-`String` producer predicate.
//! - [`trip_count`] — [`trip_count::static_trip_count`]: the one span
//!   arithmetic over a literal-bounded range, read by the auto-vectoriser's
//!   profitability test and by the back-edge branch-weight stamp, which
//!   must not be able to disagree about which loops are short.
//! - [`schedule_report`] — the one sink turning a scheduler
//!   [`OrderError`](axle_sema_kernel::pass::OrderError) into an internal
//!   diagnostic.

pub(crate) mod local_writes;
pub(crate) mod ownership_facts;
pub(crate) mod param_capture;
pub(crate) mod reclaim_facts;
pub(crate) mod schedule_report;
pub(crate) mod string_facts;
pub(crate) mod trip_count;
