//! The analyses phase — where a program's shape becomes a **fact codegen can read**
//! instead of one it would re-derive.
//!
//! Each pass answers one question about a finished HIR and records the answer on
//! the node, the definition or a program-level table. The order, the `analyses_run`
//! bookkeeping and the `-O0` floor are the [`schedule`] table's; [`run_all`] is the
//! one door into it.
//!
//! Not every module here is a pass. One with no [`schedule`] row is a **mechanism**
//! the rows share — [`call_graph`], [`div_facts`], [`enumerated_calls`],
//! [`inline_expansion`], [`mul_induction`], [`nonneg_facts`], [`purity_compose`],
//! [`return_summary`] — deciding nothing of its own: a pass calls it and records the
//! answer. A new mechanism belongs beside them; a new *pass* needs a table row,
//! where its order and its `analyses_run` bit live.
//!
//! **"Read-only" is about the *program's meaning*, not about `&mut`.** Almost every
//! pass writes — a stamp is a write — and the guarantee is narrower: a stamp only
//! ever *adds* an answer, so skipping it leaves the conservative default and cannot
//! change what the program does. Seven rows are not that shape: `realloc_idiom`,
//! `fault_lower`, `accessor_coalesce`, `narrowing_roundtrip`, `mersenne_modulo`,
//! `trait_box_synth` and `field_inline` are built from
//! [`axle_sema_kernel::pass::RewritePass`], which declares what its rewrite
//! invalidates. A new pass that rewrites the HIR must be one of those, or belongs in
//! [`crate::hir_passes`] with the structural transforms.
//!
//! # The folders
//!
//! Rows are grouped by **the fact they stamp**, not the Rust type: `effects/` (what a
//! call does), `bounds/`, `length/`, `arithmetic/`, `memory/`, `layout/`,
//! `dispatch/`, `abi/`, `loops/` and `shared/` (the mechanisms no row runs). Every
//! module is re-exported below, so `crate::hir_analyses::may_throw` answers
//! `may_throw.rs` wherever the folder put it. `mod.rs`, [`schedule`] and its
//! row vocabulary `schedule_row` are what no folder can hold: the wiring, the
//! ordered table, and the types that qualify its rows. [`schedule_bounds`] is a
//! slice of that table, split off so the table file stays readable.
//!
//! # Run order
//!
//! The phase runs **after** the structural rewrite phase ([`crate::hir_passes`]),
//! and that split is load-bearing: [`termination`] reads each block's last statement
//! as its real terminator, and [`tail_call`] requires the call to be the syntactic
//! tail of its function. A transform injecting trailing drop / cleanup statements
//! must rewrite the HIR first, or both analyses read an invalidated tail. Within the
//! phase, order is authored as data in [`schedule`] and validated against each row's
//! `requires` in every profile.

pub(crate) mod abi;
pub(crate) mod arithmetic;
pub(crate) mod bounds;
pub(crate) mod dispatch;
pub(crate) mod effects;
pub(crate) mod layout;
pub(crate) mod length;
pub(crate) mod loops;
pub(crate) mod memory;
pub(crate) mod shared;

// The rows, re-exported so a folder is organisation and not a path.

pub(crate) use abi::{
    call_convention, crate_symbols, load_abi_attrs, main_signature, param_abi_attrs,
    param_ref_attrs, read_only_forwarding, return_pointer_claim, window_claims,
};
pub(crate) use arithmetic::{
    assume_utility, div_guard, index_signedness, loop_invariant_divisor, nonneg_params,
    positive_range, scalar_signedness,
};
pub(crate) use bounds::{
    accessor_coalesce, bounds_dom, bounds_redundancy, narrowing_roundtrip, range, relational,
};
pub(crate) use dispatch::{
    atomic_lowering, inline_decision, intrinsic_lowering, site_constructor, subclass_closure,
    template_body, trait_box_synth, trait_dispatch_rows, trait_impl_closure,
};
pub(crate) use effects::{
    arena_usage, call_effects, callee_writes, cold_fn, error_numbering, failure_record,
    hash_key_usage, may_throw, nofree, purity, tail_call, tail_expr, termination,
};
pub(crate) use layout::{access_bytes, field_inline, field_layout, field_receiver, rtti_layout};
pub(crate) use length::{entry_counts, field_len, len_source};
pub(crate) use loops::{
    loop_bounds_hoist, loop_shape, loop_unroll, short_trip, trip_count, unpredictable_branch,
};
pub(crate) use memory::{
    abandoned_release, address_taken, alloc_routing, ctor_init, enum_teardown,
    ffi_string_ownership, join_release, loop_arena_scope, monitor_exclusion, object_sharing,
    returns_owned_string, shared_weak_usage, thread_locality, thread_result_release, zero_init,
};
pub(crate) use shared::{enumerated_calls, inline_expansion, mul_induction, nonneg_facts};

// Mechanisms this phase alone reaches — the reach `mod` gave them, retained
// by the restriction rather than by a private alias: a bare `use` would hide
// the name from the module tree a doc reference resolves against.

pub(in crate::hir_analyses) use memory::array_count_check_downgrade;
pub(in crate::hir_analyses) use shared::{
    call_graph, callee_lists, div_facts, purity_compose, return_summary,
};

pub(crate) mod schedule;
mod schedule_bounds;
mod schedule_calls;
mod schedule_row;

use axle_common::Profiler;

use axle_hir::program::HirProgram;

use axle_sema_kernel::pass::Drive;

use crate::pass::report::report_schedule_error;
use crate::pass::watch;
use crate::SemanticError;

use schedule_row::AnalysesCtx;

/// Run every read-only analysis on `program` and flip the matching
/// `analyses_run` bit. The order, the per-analysis timing, and the bit-flip are
/// driven by [`axle_sema_kernel::pass::Pipeline`]; the concrete list of
/// analyses (the policy) lives in [`schedule`]. Adding a new analysis means
/// adding one table row there plus its field on
/// `axle_hir::program::AnalysesRun` — no separate manual flip, no separate
/// registration list. A malformed table surfaces as an internal diagnostic in
/// `errors` instead of running out of order.
///
/// `run_optional` is the level: `false` (the `-O0` floor) skips every row marked
/// [`schedule_row::optional`], each of which documents the conservative default
/// its absent stamp leaves behind.
pub(crate) fn run_all(
    program: &mut HirProgram,
    run_optional: bool,
    prof: Option<&Profiler>,
    errors: &mut Vec<SemanticError>,
) {
    let ctx = AnalysesCtx { run_optional };
    match schedule::analyses_table() {
        Ok(mut table) => {
            table.run_observed(
                program,
                Drive {
                    sink: &mut (),
                    ctx: &ctx,
                    prof,
                    observer: watch::observer(),
                },
            );
        }
        Err(e) => report_schedule_error(errors, &e),
    }
}
