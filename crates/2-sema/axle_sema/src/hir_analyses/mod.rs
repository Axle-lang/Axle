//! The analyses phase — where a program's shape becomes a **fact codegen can
//! read** instead of one it would have to re-derive (CONV-001).
//!
//! Each module here answers one question about a finished HIR and records the
//! answer: on the node (`HirFieldExpr::load_attrs`, `HirLocal::load_nonnull`,
//! `HirFunction::ctor_inits_all`), on the definition
//! ([`axle_hir::ClassFacts`]), or in a program-level table
//! (`HirProgram::purity`, `HirProgram::subclass_closure`). The order, the
//! `analyses_run` bookkeeping and the `-O0` floor are the [`schedule`] table's;
//! [`run_all`] is the one door into it.
//!
//! **"Read-only" is about the *program's meaning*, not about `&mut`.** Almost
//! every pass here writes — a stamp is a write — and the guarantee that holds
//! the phase together is narrower and more useful: a stamp only ever *adds* an
//! answer, so skipping it leaves the conservative default and cannot change
//! what the program does. Three rows are genuinely not that shape and say so by
//! construction: `realloc_idiom`, `fault_lower` and `trait_box_synth` are built
//! from [`axle_sema_kernel::pass::RewritePass`], which declares what its rewrite
//! invalidates. A new pass that rewrites the HIR must be one of those, or it
//! belongs in [`crate::hir_passes`] with the structural transforms.
//!
//! # Run order
//!
//! The phase runs **after** the structural rewrite phase
//! ([`crate::hir_passes`]), and that split is load-bearing for two passes in
//! particular:
//!
//! - [`termination`] expects each block's last statement to be its
//!   real terminator — a transform that injects synthetic trailing
//!   statements (drop / cleanup insertion for refcounted bindings) must
//!   rewrite the HIR *before* termination runs, otherwise the analysis
//!   sees the pre-drop tail and mis-classifies fall-through paths.
//! - [`tail_call`] requires the call expression to be the syntactic
//!   tail of its enclosing function; a drop / cleanup inserted after
//!   the call would invalidate every tail-call decision the pass
//!   makes.
//!
//! Within the phase, order is authored as data in [`schedule`] and validated
//! against each row's `requires` column in every build profile.

pub mod access_bytes;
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
pub mod field_len;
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
pub mod positive_range;
pub mod purity;
mod purity_compose;
pub mod range;
pub mod relational;
pub mod returns_owned_string;
pub mod rtti_layout;
pub mod scalar_signedness;
pub mod shared_weak_usage;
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

use axle_common::Profiler;
use axle_hir::HirProgram;

use crate::pass::report::report_schedule_error;
use crate::pass::watch;
use crate::SemanticError;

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
            table.run_observed(program, &mut (), &ctx, prof, watch::observer());
        }
        Err(e) => report_schedule_error(errors, &e),
    }
}
