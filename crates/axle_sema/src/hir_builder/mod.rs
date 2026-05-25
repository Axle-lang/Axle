//! AST → HIR construction.
//!
//! [`build_hir`] / [`build_with_ctx`] consume a pure AST and
//! produce an owned [`HirProgram`] + the accumulated
//! [`SemanticError`] list. Conversion is split into thematic
//! submodules (literals, arith, assignment, …) under [`expr`] /
//! [`stmt`]; orchestration lives here and in [`passes`].

pub mod analysis;
pub mod bounds;
pub mod checks;
pub mod ctx;
pub mod declaration_visitor;
pub mod expr;
pub mod function;
pub mod int_eval;
pub mod null_propagate;
pub mod null_scope;
mod passes;
pub mod scope;
pub mod stdlib_class;
pub mod stmt;
mod synthesis;
pub mod tables;
pub mod transforms;
pub mod type_def;
pub mod types;
pub(crate) mod util;

pub(crate) use ctx::LowerCtx;

use crate::SemanticError;
use axle_ast::Program;
use axle_hir::HirProgram;

/// Entry point — convert an AST program to a `HirProgram`.
///
/// Two-pass so declaration order does not constrain references
/// (an `impl`-of-Interface struct may precede the interface; a
/// function may call another defined below it):
///
/// 1. **Pre-pass** — walk the AST, assign a `TypeId` to every
///    `StructDecl` / `ClassDecl` / `InterfaceDecl` / `EnumDecl` /
///    `TypeAliasDecl` and a `FunctionId` to every `FunctionDecl`
///    (plus class methods under `Class::method` mangled names).
///    No body is walked; only names. IDs are recorded in
///    `ctx.naming.ids.types_by_name` / `ctx.naming.ids.functions_by_name` so every
///    subsequent resolver step is position-independent.
///
/// 2. **Conversion pass** — walk again and convert each declaration
///    to its HIR counterpart. Stubs pushed in the same order slot
///    into the IDs allocated in pre-pass.
///
/// Errors accumulated in `ctx` become the `Err` variant; otherwise
/// Options controlling the HIR builder run. Single source of truth
/// for sema configuration; every entry point routes through
/// [`build_hir_with_opts`] (re-exported as
/// [`crate::analyze_with_opts`]).
#[derive(Clone)]
pub struct AnalyzeOptions<'a> {
    /// Real stdlib metadata emitted by `axle_stdlib`'s build
    /// pipeline, or `None` to use the empty fallback (tests /
    /// early bring-up).
    pub stdlib_meta: Option<&'a axle_hir::stdlib_metadata::StdlibMetadata>,
    /// `true` when compiling a stdlib `.axle` source file.
    /// Suppresses `E0014` for exception types like `IOException`
    /// that are referenced in `throws` clauses but not declared as
    /// classes in the same file.
    pub is_stdlib_module: bool,
    /// `true` to run the trivial-function inliner. Default `true`
    /// for compilation paths (matches the "compile fast at -O0"
    /// goal). Disabled by LSP / hover / signature-help paths where
    /// preserving the user's `Call` shape matters more than raw
    /// performance — the inliner replaces Calls with substituted
    /// bodies, which would otherwise hide the callee from those
    /// queries.
    pub inline_trivial: bool,

    /// SIMD capabilities of the target CPU (parsed from
    /// `inkwell::TargetMachine::get_host_cpu_features()` or the
    /// `--target` triple). Sema reads this when validating
    /// `@vectorize(width: N)` so requests the target can't satisfy
    /// surface as E0292 instead of producing IR the host can't
    /// execute. `None` falls back to
    /// `SimdCapabilities::baseline()` (SSE2 / NEON 128-bit).
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,

    /// `true` to require a top-level `fn main(): i32 | void`. The
    /// CLI/codegen path keeps this on so missing-entry-point errors
    /// surface as E0001 instead of late linker failures. LSP /
    /// hover / partial-edit analysis paths flip this off — an
    /// in-progress source mid-edit naturally lacks `main` and
    /// shouldn't flood diagnostics.
    pub require_main: bool,
}

impl<'a> Default for AnalyzeOptions<'a> {
    fn default() -> Self {
        Self {
            stdlib_meta: None,
            is_stdlib_module: false,
            inline_trivial: true,
            simd_capabilities: None,
            require_main: true,
        }
    }
}

impl<'a> AnalyzeOptions<'a> {
    /// Standard CLI / codegen path: no stdlib metadata, all checks
    /// at their default permissivity, inliner on. Equivalent to
    /// [`AnalyzeOptions::default`] but easier to read at call sites.
    pub fn for_user() -> Self {
        Self::default()
    }

    /// Compile a stdlib `.axle` source file. Suppresses `E0014` for
    /// implicit exception types (`IOException`, …) referenced in
    /// `throws` clauses but not declared in the same file.
    pub fn for_stdlib() -> Self {
        Self {
            stdlib_meta: None,
            is_stdlib_module: true,
            inline_trivial: true,
            simd_capabilities: None,
            require_main: false,
        }
    }

    /// User program compiled against the deserialised
    /// `stdlib_meta.bin`. Production entry point for `axle_cli`
    /// once the real metadata is loaded.
    pub fn with_stdlib(meta: &'a axle_hir::stdlib_metadata::StdlibMetadata) -> Self {
        Self {
            stdlib_meta: Some(meta),
            is_stdlib_module: false,
            inline_trivial: true,
            simd_capabilities: None,
            require_main: true,
        }
    }

    /// Stdlib `.axle` source compiled against externally-supplied
    /// metadata (e.g. the runtime metadata when stdlib classes
    /// extend types declared in `axle_runtime/axle/lang.axle`).
    /// Combines `for_stdlib`'s relaxations with `with_stdlib`'s
    /// resolution table so `class IOException extends Exception`
    /// finds `Exception` in `runtime/lang` without the stdlib
    /// having to redeclare it.
    pub fn for_stdlib_with(meta: &'a axle_hir::stdlib_metadata::StdlibMetadata) -> Self {
        Self {
            stdlib_meta: Some(meta),
            is_stdlib_module: true,
            inline_trivial: true,
            simd_capabilities: None,
            require_main: false,
        }
    }

    /// Builder-style toggle for the trivial-function inliner. LSP
    /// callers set this to `false` so `Call` shapes survive into
    /// the analysis result for hover / signature-help queries.
    pub fn with_inline_trivial(mut self, enabled: bool) -> Self {
        self.inline_trivial = enabled;
        self
    }

    /// Builder-style toggle for the no-main check. LSP / partial-edit
    /// analysis paths set this to `false` so an in-progress source
    /// without a top-level `main` doesn't drown the diagnostics view.
    pub fn with_require_main(mut self, enabled: bool) -> Self {
        self.require_main = enabled;
        self
    }
}

/// Unified entry point — wired through `crate::analyze_with_opts`.
pub fn build_hir_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let mut ctx = match opts.stdlib_meta {
        Some(m) => LowerCtx::with_stdlib_metadata(m.clone()),
        None => LowerCtx::new(),
    };
    ctx.is_stdlib_module = opts.is_stdlib_module;
    ctx.inline_trivial = opts.inline_trivial;
    ctx.simd_capabilities = opts.simd_capabilities;
    ctx.require_main = opts.require_main;
    build_with_ctx(ast, ctx)
}

fn build_with_ctx(ast: &Program, mut ctx: LowerCtx) -> Result<HirProgram, Vec<SemanticError>> {
    // Stdlib synthesis runs **first** so the ids it allocates on
    // `program.functions` / `program.types` take slots 0..N.
    // `passes::preregister_ids` then starts its reservation
    // counters from `len()` so user functions / types occupy N..,
    // keeping `functions_by_name` and `types_by_name` lookups
    // consistent with the positions `passes::lower_declarations`
    // ultimately pushes to.
    //
    // Prelude injection runs **before** explicit `use` synthesis so
    // a user `use` referring to a prelude name is harmlessly a
    // no-op (the function is already registered).
    synthesis::synthesize_prelude(&mut ctx);
    synthesis::synthesize_imports(&mut ctx, ast);
    // Force-materialise stdlib classes referenced by user `extends`
    // / `implements` clauses **before** `preregister_ids` assigns
    // user TypeIds. Lazy synthesis at lowering time used to land the
    // stdlib class in a slot the user class had already reserved,
    // shifting `program.types` so naming-table ids stopped matching
    // the actual positions — every `new Foo(...)` / `catch (Foo e)`
    // would then resolve through the wrong TypeId. Closing the
    // window here keeps the id ↔ position invariant tight.
    synthesis::synthesize_user_class_bases(&mut ctx, ast);
    passes::preregister_ids(&mut ctx, ast);
    passes::preregister_signatures(&mut ctx, ast);
    passes::lower_declarations(&mut ctx, ast);

    // End of name-registration phases. `lower_declarations` walks
    // function bodies and may register nested-function names
    // discovered there, so freeze runs only after that pass — Phase 2
    // (const_fold, escape, ownership, …) must not mutate name → id
    // mappings; the assert in `IdTable::assert_unfrozen` guards
    // every typed setter against post-freeze drift.
    ctx.naming.ids.freeze();

    // Hand the next-id high-water mark to the program so Phase 2
    // passes (e.g. `inline_trivial`) can mint additional ids on top
    // of the same counter. Without this, an inliner that clones a
    // body would duplicate every `HirNodeId` in the cloned subtree.
    ctx.program.next_node_id = ctx.next_hir_node_id();

    let mut errors = ctx.take_errors();
    if errors.is_empty() {
        // Route the four extant transforms through TransformPipeline.
        // The split into `run_pre_check` / `run_post_check` preserves
        // the existing ordering invariant — const_fold + escape run
        // before the blocking checks, inline_trivial + slot_class run
        // after — while making future transforms a one-line addition
        // to `pipeline.rs` rather than another insertion here.
        // LSP / hover paths flip `inline_trivial` off via
        // `AnalyzeOptions::with_inline_trivial(false)` so `Call`
        // shapes survive for signature-help queries; the
        // `for_lsp()` preset also disables DCE / peephole /
        // strength-reduce because those rewrite or remove user
        // expressions the LSP span index relies on.
        let pipeline_cfg = if ctx.inline_trivial {
            transforms::pipeline::PipelineConfig::for_opt_level(0)
        } else {
            transforms::pipeline::PipelineConfig::for_lsp()
        };

        // Phase A + B (allocation half) — pure literal folding
        // (`2 + 3` → `5`) and HIR-based escape analysis. Folding
        // never invents ownership edges, so it's safe before sema's
        // sécurité walkers; escape promotion produces the storage
        // shape the walkers analyse against.
        transforms::pipeline::run_pre_check(&mut ctx.program, &pipeline_cfg);

        // Ownership diagnostics (E0281 mut-never-mutated +
        // flow-sensitive tracker E0501-E0508). The branch-blind
        // counter (E0280) is retired; the flow tracker is the sole
        // path now.
        checks::ownership::check(&ctx.program, &mut errors);
        // Insert `RefcountInc` at every alias site of a HeapShared
        // binding so the scope-exit `RefcountDec` emitted by
        // `drop_insertion` lands on a count that matches the live
        // reference set. Runs between the ownership walker (which
        // observes the user-visible shape) and `drop_insertion`
        // (which consumes the balanced incs).
        transforms::refcount_balance::run(&mut ctx.program);
        // Refcount drop insertion. Runs after `ownership::check` so
        // the walker observes the user-visible binding shape, and
        // before `may_throw` so the freshly-inserted dec calls are
        // counted in the propagation.
        transforms::drop_insertion::run(&mut ctx.program, &mut errors);
        // Checked-exception propagation (E0005).
        checks::exception_check::check(&ctx.program, &mut errors);
        // Control-flow validity + reachability (E0008 / E0013
        // break/continue outside loop, E0001 non-bool condition,
        // E0009 missing return value, E0001 missing return).
        checks::flow::check(&ctx.program, &mut errors);
        // Return-expression type compatibility (E0001) — separate
        // from `flow::check` because it's a type rule, not a
        // control-flow one.
        checks::return_type::check(&ctx.program, &mut errors);
        // Reject standalone `a..b` — range only has a codegen
        // lowering as the iterable of a for-of / for-in.
        checks::range_check::check(&ctx.program, &mut errors);
        // Linear-use analysis on `Future<T>` handles — reject
        // a second `await` on the same one-shot binding (E0510).
        checks::double_await::check(&ctx.program, &mut errors);
        // Reject a `Closeable`-implementing local that never observes
        // a `close()` call (E0511) — resource leak.
        checks::closeable_check::check(&ctx.program, &mut errors);
        // Reject HIR shapes codegen doesn't yet lower (lambdas, async
        // blocks, try-with-resources, unset, nested type decls,
        // top-level globals, unresolved imports) with a span.
        // E0700-E0706. Without this walker, codegen would surface a
        // spanless `CodegenError::Unsupported`.
        checks::unsupported_features::check(&ctx.program, &mut errors);
        // Surface "no main function" as a sema diagnostic instead of
        // a late linker error. Off for stdlib modules (libraries —
        // the user binary brings its own main) and for LSP /
        // partial-edit analysis (mid-edit sources naturally lack
        // `main`).
        if ctx.require_main && !ctx.is_stdlib_module {
            checks::main_present::check(&ctx.program, &mut errors);
        }

        // Phase B (inlining half) + Phase F. Trivial inliner runs
        // AFTER the safety walkers — an inlined body could surface
        // consume / borrow patterns the original `Call` shape never
        // exposed, so running it earlier would risk false
        // positives. Storage-class annotation runs LAST so it
        // observes the final post-inline HIR shape.
        transforms::pipeline::run_post_check(&mut ctx.program, &pipeline_cfg);

        // `may_throw` fixpoint: which user functions can propagate
        // an exception. Drives codegen's polling-skip optimisation
        // — calls to non-throwing callees skip the post-call
        // `axle_has_exception` check entirely. Runs after
        // inline_trivial / slot_class so the function bodies
        // observed are final.
        analysis::may_throw::compute(&mut ctx.program);
        ctx.program.analyses_run.may_throw = true;
        // Tail-call detector runs after every structural transform so
        // the inlined / slot-class-final HIR is what's analysed.
        analysis::tail_call::compute(&mut ctx.program);
        ctx.program.analyses_run.tail_call = true;
        // Per-fn purity classification — populates `program.purity`
        // so codegen can stamp `memory(none)` on provably-pure
        // helpers. Conservative: only the pure-arith shape lights up
        // today; calls / loads / stores fall back to `Unknown`.
        analysis::purity::run(&mut ctx.program);
        ctx.program.analyses_run.purity = true;
        // Per-fn termination — populates `program.termination` so
        // codegen can stamp `willreturn` / `mustprogress`.
        // Conservative: bodies with any loop or direct self-recursion
        // fall back to `Unknown` (no flag).
        analysis::termination::compute(&mut ctx.program);
        ctx.program.analyses_run.termination = true;
        // Per-fn arena usage — populates `HirFunction::uses_arena` so
        // codegen's exit paths (`emit_arena_reset_if_used`) can
        // short-circuit on a single field read instead of re-walking
        // the body.
        analysis::arena_usage::compute(&mut ctx.program);
        ctx.program.analyses_run.arena_usage = true;
        // Per-fn FFI-string ownership — flags locals that hold an
        // owned `AxleString` returned from a `#[axle_native]` shim so
        // codegen can free the libc buffer at function exit.
        analysis::ffi_string_ownership::compute(&mut ctx.program);
        ctx.program.analyses_run.ffi_string_ownership = true;
        // Per-ctor "all fields initialised" classification —
        // populates `HirFunction::ctor_inits_all` so codegen can skip
        // the pre-ctor `memset(self, 0)` at every `new T(args)` site
        // when the ctor is provably total.
        analysis::ctor_init::run(&mut ctx.program);
        ctx.program.analyses_run.ctor_init = true;
        // Per-loop "body has outer-continue" classification —
        // populates `HirForOfStmt::has_outer_continue` /
        // `HirForInStmt::…` so codegen can pick the increment-folded
        // vs dedicated `update_bb` shape without re-walking the body.
        analysis::loop_shape::run(&mut ctx.program);
        ctx.program.analyses_run.loop_shape = true;
        // Per-allocation-site tier decision — populates
        // `HirAllocation::strategy`, `HirArenaAllocation::strategy`,
        // `HirMallocArray::{strategy, runtime_check}` and
        // `HirExprKind::ArrayRepeat::strategy` so codegen dispatches
        // on the variant instead of re-running the codegen-side
        // size/threshold waterfall. Must run after `uninit_alloc`
        // (the transforms phase) so the classifier sees the final
        // `ArrayRepeat.uninit_ok` value.
        analysis::alloc_routing::run(&mut ctx.program);
        ctx.program.analyses_run.alloc_routing = true;
        // Per-loop arena-scope classification — stamps
        // `arena_per_iteration = true` on loop variants whose body
        // allocates into the arena without leaking refs past the
        // iteration boundary. Codegen wraps the body between
        // `axle_arena_mark` / `axle_arena_reset_to_mark` so peak
        // arena RSS stays bounded by one iteration's footprint.
        analysis::loop_arena_scope::compute(&mut ctx.program);
        ctx.program.analyses_run.loop_arena_scope = true;
        // Per-loop unroll/vectorize directive — combines the
        // source-level `@vectorize` hint with the heuristic
        // detectors moved out of codegen (small-trip + nested,
        // non-affine indexed read, strided scatter) into a single
        // `LoopUnrollDirective` codegen reads off the loop payload.
        analysis::loop_unroll::run(&mut ctx.program);
        ctx.program.analyses_run.loop_unroll = true;
        // Per-expression signedness stamps on `HirIndexExpr` /
        // `HirRangeBinary` plus the per-local `known_nonneg` flag.
        // Codegen reads the stamps to pick `zext` vs `sext` and
        // `ULT`/`SLT` — the historic `BindingState::nonneg_locals`
        // repopulated by every `for_of_range` is replaced with a
        // sema decision.
        analysis::index_signedness::run(&mut ctx.program);
        ctx.program.analyses_run.index_signedness = true;
        // Per-fn effective return type — populates
        // `HirFunction::effective_return_type` so codegen reads the
        // LLVM-side type (with `void main` → `i32 main` promotion
        // already applied) instead of re-deriving it from
        // `f.name == "main"`.
        analysis::main_signature::run(&mut ctx.program);
        ctx.program.analyses_run.main_signature = true;
        // Per-parameter LLVM-ABI attr summary — populates
        // `HirParameter::abi_attrs` so codegen applies `nonnull` /
        // `noundef` from a stamp instead of matching
        // `HirType::HeapOwned|HeapShared|Borrow|ArenaRef` at lowering
        // time.
        analysis::param_abi_attrs::run(&mut ctx.program);
        ctx.program.analyses_run.param_abi_attrs = true;
        // Per-function `alwaysinline` decision.
        // Populates `HirFunction::inline_hint` so codegen's
        // `optimization::inline_hint::apply_if_trivial` reads the
        // stamp instead of recomputing the body shape.
        analysis::inline_decision::run(&mut ctx.program);
        ctx.program.analyses_run.inline_decision = true;
        // Per-class subclass closure — populates
        // `HirProgram::subclass_closure` so codegen's exception
        // dispatch looks up the matching class set in O(1) per catch
        // instead of recomputing the transitive `extends` closure
        // (O(N×K) for N classes and K catches in the program).
        analysis::subclass_closure::run(&mut ctx.program);
        ctx.program.analyses_run.subclass_closure = true;
        #[cfg(debug_assertions)]
        {
            ctx.program.assert_well_formed();
            ctx.program.assert_analyses_ran();
            ctx.program.validate_references();
        }
        if errors.is_empty() {
            Ok(ctx.program)
        } else {
            sort_errors(&mut errors);
            Err(errors)
        }
    } else {
        sort_errors(&mut errors);
        Err(errors)
    }
}

/// Stable sort by `(span.start, code)` so the error ordering is
/// deterministic across pass reshuffles. LSP / CLI consumers can
/// rely on the diagnostic list matching source order; tests stop
/// breaking when a refactor accidentally reverses the visit order
/// of two passes that report independent errors.
fn sort_errors(errors: &mut [SemanticError]) {
    errors.sort_by_key(|e| (e.span.start(), e.code as u32));
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;

    #[test]
    fn build_hir_returns_empty_program_for_empty_ast() {
        // Disable the no-main check — this exercises HIR shape on an
        // empty AST, not the entry-point rule.
        let ast = Program::empty(Span::dummy());
        let opts = AnalyzeOptions::default().with_require_main(false);
        let hir = build_hir_with_opts(&ast, opts).expect("empty program should not error");
        assert!(hir.functions.is_empty());
        assert!(hir.types.is_empty());
        assert!(hir.lambdas.is_empty());
    }

    #[test]
    fn build_hir_rejects_empty_program_when_require_main() {
        let ast = Program::empty(Span::dummy());
        let err = build_hir_with_opts(&ast, AnalyzeOptions::default())
            .expect_err("empty program should error when require_main is on");
        assert!(
            err.iter()
                .any(|e| e.message.contains("no `main` function defined")),
            "expected NoMainFunction diagnostic, got {:?}",
            err
        );
    }
}
