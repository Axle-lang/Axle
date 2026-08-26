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
//! Modules — the list is the folder, and a module missing from it is a shared
//! fact nobody knows is shared:
//! - [`call_graph`] — the one call-site → body resolution, and the graph built
//!   from it. The class → constructor index, the positional method lookup, the
//!   implicit ctor edge a `new T(...)` node carries with its receiver shift,
//!   the `FunctionId` → node position map, and the `(function, parameter)` node
//!   index the two parameter-flow fixpoints address by. It **reports** a
//!   resolution miss rather than judging one, because the conservative
//!   direction belongs to the fact being proven and not to the graph.
//! - [`cfg_descent`] — the one HIR body → control-flow-graph descent, generic
//!   over the payload a caller hangs on each node.
//! - [`ownership_facts`] — [`ownership_facts::OwnershipFacts`]: the one
//!   call-target → `FunctionId` resolver + per-parameter `own` ownership
//!   table, built once from the program.
//! - [`param_store_away`] — the body-derived "does this callee park this
//!   parameter somewhere that outlives the call" table, read by
//!   [`ownership_facts::OwnershipFacts`] **before** the declared convention:
//!   `own` is the right to release, not a statement about what happens to the
//!   value, and a borrowed parameter written into a field is retained in fact
//!   while declaring that it is not.
//! - [`param_capture`] — [`param_capture::captured_params`]: the one
//!   escape / capture walk, read by the `Consumes`/`Borrows` refcount
//!   convention (check phase) and the `readonly`/`writeonly`/`nocapture`
//!   ABI-attribute stamp (analyses phase).
//! - [`local_writes`] — [`local_writes::written_locals`]: the one
//!   which-locals-does-this-body-write scan, read by the immutable-`let` fold
//!   and by the length-source completion, both of which are unsound over a
//!   local the body re-binds.
//! - [`rc_coownership`] — the one classifier of a strong-refcount
//!   binding's co-ownership state, so the `RefcountInc`
//!   (`hir_passes::refcount_balance`) and the scope-exit `RefcountDec`
//!   (`hir_passes::drop_insertion`) are decided by a single verdict. A dec
//!   without its inc is a premature free, not a leak.
//! - [`unwind_sites`] — the one list of which HIR expressions carry an unwind
//!   edge, and the one accessor pair for the cleanups they replay. The writer
//!   (drop insertion), the frame rewrite (async lowering) and the atomicity
//!   stamp (thread locality) all read the set from here, so none can cover a
//!   shorter list than the others.
//! - [`facts`] — sema's invalidation domain: which derived facts a rewrite can
//!   spoil, and the hook the pass driver applies for a row that says it spoils
//!   one. The kernel owns the machinery; the facts are Axle's.
//! - [`string_facts`] — the shared owned-`String` producer predicate.
//! - [`reclaim_facts`] — the move predicates shared by the field reclaim and
//!   the flow-sensitive local one, so a value read as moved by one and live by
//!   the other cannot be released twice.
//! - [`int_transfers`] — the one mapping from an Axle integer operator to its
//!   kernel interval transfer, so two passes cannot disagree about what an
//!   operation does to a proven bound.
//! - [`schedule_report`] — the one sink turning a scheduler
//!   [`OrderError`](axle_sema_kernel::pass::OrderError) into an internal
//!   diagnostic.

pub(crate) mod call_graph;
pub(crate) mod cfg_descent;
pub(crate) mod facts;
pub(crate) mod int_transfers;
pub(crate) mod local_writes;
pub(crate) mod ownership_facts;
pub(crate) mod param_capture;
pub(crate) mod param_store_away;
pub(crate) mod rc_coownership;
pub(crate) mod reclaim_facts;
pub(crate) mod schedule_report;
pub(crate) mod string_facts;
pub(crate) mod unwind_sites;
