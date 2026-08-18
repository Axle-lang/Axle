//! Read-only analyses — passes that produce a derived set
//! (`may_throw` predicate) without mutating the `HirProgram`.
//!
//! # Run order
//!
//! Every analysis here runs **after** the structural rewrite phase
//! (`super::transforms`). The split is load-bearing for two passes
//! in particular:
//!
//! - [`termination`] expects each block's last statement to be its
//!   real terminator — any future transform that injects synthetic
//!   trailing statements (drop / cleanup insertion for refcounted
//!   bindings being the obvious upcoming case) must rewrite the HIR
//!   *before* termination runs, otherwise the analysis sees the
//!   pre-drop tail and mis-classifies fall-through paths.
//! - [`tail_call`] requires the call expression to be the syntactic
//!   tail of its enclosing function; a drop / cleanup inserted after
//!   the call would invalidate every tail-call decision the pass
//!   makes.
//!
//! Adding a new transform that inserts statements: land it in
//! `super::transforms`, not here.

pub mod address_taken;
pub mod alloc_routing;
pub mod arena_usage;
pub mod assume_utility;
pub mod bounds_dom;
pub mod bounds_redundancy;
pub mod buf_count;
pub mod call_effects;
mod call_graph;
pub mod cold_fn;
pub mod ctor_init;
mod div_facts;
pub mod div_guard;
pub(crate) mod enumerated_calls;
pub mod ffi_string_ownership;
pub mod field_inline;
pub mod field_layout;
pub mod hash_key_usage;
pub mod index_signedness;
pub mod inline_decision;
pub(crate) mod inline_expansion;
pub mod intrinsic_lowering;
pub mod len_source;
pub mod length_narrowing;
pub mod load_abi_attrs;
pub mod loop_arena_scope;
pub mod loop_bounds_hoist;
pub mod loop_invariant_divisor;
pub mod loop_shape;
pub mod loop_unroll;
pub mod main_signature;
mod malloc_check_downgrade;
pub mod may_throw;
pub mod mul_induction;
pub mod nofree;
pub(crate) mod nonneg_facts;
pub mod nonneg_params;
pub mod param_abi_attrs;
pub mod param_ref_attrs;
pub(crate) mod pass_watch;
pub mod positive_range;
pub mod purity;
pub mod range;
pub mod relational;
pub mod returns_owned_string;
pub mod rtti_layout;
pub mod scalar_signedness;
pub mod shared_weak_usage;
pub mod slot_preserving;
pub mod subclass_closure;
pub mod tail_call;
pub mod tail_expr;
pub mod template_body;
pub mod termination;
pub mod thread_locality;
pub mod trait_box_synth;
pub mod trait_dispatch_rows;
pub mod trait_impl_closure;
pub mod trip_count;
pub mod zero_init;

mod return_summary;
/// The analyses table. `pub(crate)` so the whole-pipeline order check in
/// `hir_builder::pipeline::whole_order` can read this phase's `OrderSpec`s — the
/// tier rules are global, and a per-table check cannot see them.
pub(crate) mod schedule;

use crate::hir_shared::schedule_report::report_schedule_error;
use crate::SemanticError;
use axle_common::Profiler;
use axle_hir::HirProgram;

/// Run every read-only analysis on `program` and flip the matching
/// `analyses_run` bit. The order, the per-analysis timing, and the
/// bit-flip are driven by [`axle_sema_kernel::pass::Pipeline`]; the
/// concrete list of analyses (the policy) lives in [`schedule`]. Adding
/// a new analysis means adding one table row there plus its field on
/// `axle_hir::program::AnalysesRun` — no separate manual flip, no
/// separate registration list. A malformed table surfaces as an
/// internal diagnostic in `errors` instead of running out of order.
///
/// `run_optional` is the level: `false` (the `-O0` floor) skips every row marked
/// [`schedule::optional`], each of which documents the conservative default its
/// absent stamp leaves behind.
pub(crate) fn run_all(
    program: &mut HirProgram,
    run_optional: bool,
    prof: Option<&Profiler>,
    errors: &mut Vec<SemanticError>,
) {
    let ctx = schedule::AnalysesCtx { run_optional };
    match schedule::analyses_table() {
        Ok(mut table) => {
            table.run_observed(program, &mut (), &ctx, prof, pass_watch::observer());
        }
        Err(e) => report_schedule_error(errors, &e),
    }
}
