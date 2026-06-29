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

pub mod alloc_routing;
pub mod arena_usage;
pub mod call_effects;
pub mod cold_fn;
pub mod ctor_init;
pub mod ffi_string_ownership;
pub mod index_signedness;
pub mod inline_decision;
pub mod intrinsic_lowering;
pub mod load_abi_attrs;
pub mod loop_arena_scope;
pub mod loop_shape;
pub mod loop_unroll;
pub mod main_signature;
pub mod may_throw;
pub mod param_abi_attrs;
pub mod purity;
pub mod returns_owned_string;
pub mod subclass_closure;
pub mod tail_call;
pub mod tail_expr;
pub mod template_body;
pub mod termination;
pub mod trait_box_synth;
pub mod trait_vtables;
pub mod zero_init;

use axle_common::{timed, Profiler};
use axle_hir::HirProgram;

/// Run every read-only analysis on `program` and flip the matching
/// `analyses_run` bit. The driver lives here (rather than inline in
/// `hir_builder::mod`) so the analysis registration, the per-pass
/// entry point, and the bit-flip stay co-located — adding a new
/// analysis means changing only this file plus
/// `axle_hir::program::AnalysesRun` and
/// `HirProgram::assert_analyses_ran`.
pub(crate) fn run_all(program: &mut HirProgram, prof: Option<&Profiler>) {
    // Each analysis is timed individually under `--verbose`; the
    // `analyses_run` bit flip stays outside the timed window (it's a
    // single bool store, not part of the pass's cost).
    macro_rules! analysis {
        ($name:literal, $run:expr) => {
            timed(prof, $name, 2, || $run)
        };
    }

    // `may_throw` fixpoint: which user functions can propagate an
    // exception. Drives codegen's polling-skip optimisation.
    analysis!("may_throw", may_throw::compute(program));
    program.analyses_run.may_throw = true;
    // Tail-call detector — codegen reads `tail_call_sites` after
    // `build_call` and stamps the LLVM `tail` qualifier.
    analysis!("tail_call", tail_call::compute(program));
    program.analyses_run.tail_call = true;
    // Project the tail-call site set onto each `Call` node's
    // `effect.tail_position`, so codegen reads the fact off the node it
    // already holds rather than the `HirNodeId`-keyed set. Must run after
    // `tail_call::compute`.
    analysis!("call_effects", call_effects::run(program));
    program.analyses_run.call_effects = true;
    // Per-fn purity classification — drives `memory(none)`.
    analysis!("purity", purity::run(program));
    program.analyses_run.purity = true;
    // Per-fn termination — drives `willreturn` / `mustprogress`.
    analysis!("termination", termination::compute(program));
    program.analyses_run.termination = true;
    // Per-fn "always throws" — user functions whose body exits via
    // `throw` on every path. Drives the LLVM `cold` attribute.
    analysis!("cold_fn", cold_fn::run(program));
    program.analyses_run.cold_fn = true;
    // Per-fn arena usage — drives `emit_arena_reset_if_used`.
    analysis!("arena_usage", arena_usage::compute(program));
    program.analyses_run.arena_usage = true;
    // Per-fn FFI-string ownership runs earlier, BEFORE async lowering
    // (see `orchestrate::run_ffi_string_ownership`) — the matcher needs the
    // natural `let x = <native call>` shape, which lowering rewrites away.
    // Per-ctor "all fields initialised" classification — drives
    // the skip-pre-ctor-memset optimisation.
    analysis!("ctor_init", ctor_init::run(program));
    program.analyses_run.ctor_init = true;
    // Per-type "needs pre-ctor memset" decision — codegen's
    // `alloc/heap.rs` reads `HirProgram::requires_zero_init`. Must
    // run AFTER `ctor_init` (it reads `ctor_inits_all`).
    analysis!("zero_init", zero_init::run(program));
    program.analyses_run.zero_init = true;
    // Per-loop "body has outer-continue" classification — drives
    // codegen's increment-folded vs dedicated update-bb choice.
    analysis!("loop_shape", loop_shape::run(program));
    program.analyses_run.loop_shape = true;
    // Per-allocation-site tier decision — stamps `HirAllocStrategy`
    // on every alloc shape. Must run after `uninit_alloc` so the
    // classifier sees the final `ArrayRepeat.uninit_ok` value.
    analysis!("alloc_routing", alloc_routing::run(program));
    program.analyses_run.alloc_routing = true;
    // Per-loop arena-scope classification — drives the
    // mark / reset_to_mark wrapping on per-iteration arena loops.
    analysis!("loop_arena_scope", loop_arena_scope::compute(program));
    program.analyses_run.loop_arena_scope = true;
    // Per-loop unroll/vectorize directive — combines the
    // `@vectorize` source hint with the heuristic detectors moved
    // out of codegen (small-trip, non-affine, strided scatter).
    analysis!("loop_unroll", loop_unroll::run(program));
    program.analyses_run.loop_unroll = true;
    // Per-expression signedness stamps on `HirIndexExpr` /
    // `HirRangeBinary`. Codegen reads these to pick `zext` vs `sext`
    // and `ULT`/`SLT`. The per-local nonneg set computed here is the
    // internal seed for those stamps, not a field codegen consumes.
    analysis!("index_signedness", index_signedness::run(program));
    program.analyses_run.index_signedness = true;
    // Per-fn effective return type — codegen reads
    // `HirFunction::effective_return_type` (handles the
    // `void main` → `i32 main` promotion).
    analysis!("main_signature", main_signature::run(program));
    program.analyses_run.main_signature = true;
    // Per-fn implicit-tail-return shape — codegen's `lower_body`
    // reads `HirFunction::tail_expr_returns`. Must run AFTER
    // `main_signature` (it reads `effective_return_type`).
    analysis!("tail_expr", tail_expr::run(program));
    program.analyses_run.tail_expr = true;
    // Per-parameter LLVM-ABI attribute summary — codegen reads
    // `HirParameter::abi_attrs` for `nonnull` / `noundef`.
    analysis!("param_abi_attrs", param_abi_attrs::run(program));
    program.analyses_run.param_abi_attrs = true;
    // Per-field-load ABI attribute summary — codegen reads
    // `HirFieldExpr::load_attrs` for the load instruction's
    // `!nonnull` metadata.
    analysis!("load_abi_attrs", load_abi_attrs::run(program));
    program.analyses_run.load_abi_attrs = true;
    // Per-function `alwaysinline` decision — codegen reads
    // `HirFunction::inline_hint`.
    analysis!("inline_decision", inline_decision::run(program));
    program.analyses_run.inline_decision = true;
    // Per-class subclass closure — codegen's exception dispatch
    // looks up `subclass_closure[Expected]` instead of recomputing
    // the transitive `extends` closure per catch arm.
    analysis!("subclass_closure", subclass_closure::run(program));
    program.analyses_run.subclass_closure = true;
    // Per-`(trait, class)` dispatch row — codegen's trait
    // dispatch reads `trait_vtables[(iface, recv_class)]` instead of
    // re-walking method tables per call site. Depends only on the type
    // table being finalised; conformance has already been checked.
    analysis!("trait_vtables", trait_vtables::run(program));
    program.analyses_run.trait_vtables = true;
    // Primitive→trait coercion boxes — materialise one
    // `trait_vtables[(trait, box_class)]` dispatch row per synthesised box.
    // Must run AFTER `trait_vtables` (which clears and rebuilds the table
    // from the concrete class set, dropping any earlier write).
    analysis!("trait_box_synth", trait_box_synth::run(program));
    // Per-fn "is a generic-template body" stamp — codegen's pass 3 reads
    // `HirFunction::is_template_body` to skip emitting un-instantiated
    // template methods (those carry `TypeParam(i)` with no LLVM mapping).
    // Depends only on the type table being finalised (instantiation ran
    // during HIR building).
    analysis!("template_body", template_body::run(program));
    program.analyses_run.template_body = true;
    // Per-fn faithful-libm intrinsic stamp — codegen's call lowerer
    // reads `HirFunction::intrinsic` to emit `@llvm.sqrt.f64` (etc.)
    // instead of a `call @sqrt` into libm. Reads only `link_name`
    // (a source fact), so it is order-independent w.r.t. the other
    // analyses.
    analysis!("intrinsic_lowering", intrinsic_lowering::run(program));
    program.analyses_run.intrinsic_lowering = true;
}
