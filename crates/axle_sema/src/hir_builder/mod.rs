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
pub mod tables;
pub mod transforms;
pub mod type_def;
pub mod types;
pub(crate) mod util;

pub use ctx::LowerCtx;
pub use scope::{ScopeEnv, Symbol, SymbolKind};
pub use types::resolve_type;

use crate::SemanticError;
use axle_ast::{declaration::DeclarationKind, Program};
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
}

impl<'a> Default for AnalyzeOptions<'a> {
    fn default() -> Self {
        Self {
            stdlib_meta: None,
            is_stdlib_module: false,
            inline_trivial: true,
            simd_capabilities: None,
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
        }
    }

    /// Builder-style toggle for the trivial-function inliner. LSP
    /// callers set this to `false` so `Call` shapes survive into
    /// the analysis result for hover / signature-help queries.
    pub fn with_inline_trivial(mut self, enabled: bool) -> Self {
        self.inline_trivial = enabled;
        self
    }
}

/// Unified entry point — wired through `crate::analyze_with_opts`.
pub(crate) fn build_hir_with_opts(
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
    synthesize_prelude(&mut ctx);
    synthesize_imports(&mut ctx, ast);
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
        // Audit-opt P0.5: route the four extant transforms through
        // the new TransformPipeline. The split into
        // `run_pre_check` / `run_post_check` preserves the existing
        // ordering invariant — const_fold + escape run before the
        // blocking checks, inline_trivial + slot_class run after —
        // while making future P3.x transforms a one-line addition
        // to `pipeline.rs` rather than another insertion here.
        let mut pipeline_cfg = transforms::pipeline::PipelineConfig::for_opt_level(0);
        // LSP / hover paths flip `inline_trivial` off via
        // `AnalyzeOptions::with_inline_trivial(false)` so `Call`
        // shapes survive for signature-help queries; surface that
        // signal to the toggleset so the pipeline honours it.
        pipeline_cfg.transforms.inline_trivial = ctx.inline_trivial;
        // The same signal disables transforms that rewrite or remove
        // user expressions — DCE drops unused `let`s, peephole rewrites
        // arith trees, strength_reduce swaps `*` for `<<` — all of
        // which would erase nodes the LSP span index relies on.
        if !ctx.inline_trivial {
            pipeline_cfg.transforms.dce = false;
            pipeline_cfg.transforms.peephole = false;
            pipeline_cfg.transforms.strength_reduce = false;
        }

        // Phase A + B (allocation half) — pure literal folding
        // (`2 + 3` → `5`) and HIR-based escape analysis. Folding
        // never invents ownership edges, so it's safe before sema's
        // sécurité walkers; escape promotion produces the storage
        // shape the walkers analyse against.
        transforms::pipeline::run_pre_check(&mut ctx.program, &pipeline_cfg);

        // Ownership diagnostics (E0281 mut-never-mutated +
        // flow-sensitive tracker E0501-E0508). The flow tracker is
        // unconditional now that the legacy branch-blind counter
        // (`consume::check`, E0280) has been retired.
        checks::ownership::check(&ctx.program, &mut errors);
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
        // Audit AXLE_HIR_AUDIT_REPORT §4.6 / §6.1: reject HIR shapes
        // codegen doesn't yet lower (lambdas, async blocks, try-with-
        // resources, unset, nested type decls, top-level globals,
        // unresolved imports) with a span. E0700-E0706. Without this
        // walker, codegen would surface a spanless
        // `CodegenError::Unsupported`.
        checks::unsupported_features::check(&ctx.program, &mut errors);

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
        // Audit-opt P1.5: tail-call detector runs after every
        // structural transform so the inlined / slot-class-final
        // HIR is what's analysed.
        analysis::tail_call::compute(&mut ctx.program);
        // Audit P4.1: per-fn purity classification — populates
        // `program.purity` so codegen can stamp `memory(none)` on
        // provably-pure helpers. Conservative: only the pure-arith
        // shape lights up today; calls / loads / stores fall back
        // to `Unknown`.
        analysis::purity::run(&mut ctx.program);
        // Audit P4.2: per-fn termination — populates
        // `program.termination` so codegen can stamp `willreturn`
        // / `mustprogress`. Conservative: bodies with any loop or
        // direct self-recursion fall back to `Unknown` (no flag).
        analysis::termination::run(&mut ctx.program);
        // Audit AXLE_HIR_AUDIT_REPORT §3.1: per-fn arena usage —
        // populates `HirFunction::uses_arena` so codegen's exit
        // paths (`emit_arena_reset_if_used`) can short-circuit on
        // a single field read instead of re-walking the body.
        analysis::arena_usage::compute(&mut ctx.program);
        // Audit AXLE_HIR_AUDIT_REPORT §3.2: per-ctor "all fields
        // initialised" classification — populates
        // `HirFunction::ctor_inits_all` so codegen can skip the
        // pre-ctor `memset(self, 0)` at every `new T(args)` site
        // when the ctor is provably total.
        analysis::ctor_init::run(&mut ctx.program);
        // Audit AXLE_HIR_AUDIT_REPORT §3.3: per-loop "body has
        // outer-continue" classification — populates
        // `HirForOfStmt::has_outer_continue` / `HirForInStmt::…` so
        // codegen can pick the increment-folded vs dedicated
        // `update_bb` shape without re-walking the body.
        analysis::loop_shape::run(&mut ctx.program);
        // Audit AXLE_HIR_AUDIT_REPORT §5.1: per-fn effective return
        // type — populates `HirFunction::effective_return_type` so
        // codegen reads the LLVM-side type (with `void main` →
        // `i32 main` promotion already applied) instead of
        // re-deriving it from `f.name == "main"`.
        analysis::main_signature::run(&mut ctx.program);
        // Audit phase 4 (maintenance): per-parameter LLVM-ABI attr
        // summary — populates `HirParameter::abi_attrs` so codegen
        // applies `nonnull` / `noundef` from a stamp instead of
        // matching `HirType::HeapOwned|HeapShared|Borrow|ArenaRef`
        // at lowering time.
        analysis::param_abi_attrs::run(&mut ctx.program);
        // Audit V2 phase 4 #21: per-function `alwaysinline` decision.
        // Populates `HirFunction::inline_hint` so codegen's
        // `optimization::inline_hint::apply_if_trivial` reads the
        // stamp instead of recomputing the body shape.
        analysis::inline_decision::run(&mut ctx.program);
        #[cfg(debug_assertions)]
        {
            ctx.program.assert_well_formed();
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

/// Pre-pass: walk every `import` / `use` directive and synthesise
/// the stdlib type / free-function signatures the user referenced.
///
/// Runs **before** `passes::preregister_ids` so the stdlib ids
/// occupy `program.functions[0..N]`; user ids reserved later start
/// from `N`, keeping `functions_by_name` lookups consistent with
/// the positions `lower_declarations` pushes to.
///
/// Each `use` directive's leaf names route through
/// [`stdlib_class::synthesize`]; the module path is not consulted
/// — the stdlib metadata lookup accepts plain leaf names.
pub(super) fn synthesize_imports(ctx: &mut LowerCtx, ast: &Program) {
    for decl in &ast.declarations {
        if let DeclarationKind::Use(u) = &decl.kind {
            // Snapshot the metadata behind a clone so the
            // classifier doesn't fight the `&mut ctx` borrow that
            // `synthesize_module_namespace` needs.
            let stdlib = ctx.stdlib_meta.clone();
            let (symbols, modules) = passes::classify_use_bindings(&u.path, &u.tree, &stdlib);
            for (_alias, original) in &symbols {
                stdlib_class::synthesize(ctx, original, decl.span);
            }
            for (alias, prefix) in &modules {
                stdlib_class::synthesize_module_namespace(ctx, alias, prefix, decl.span);
            }
        }
    }
}

/// Auto-import every name in `stdlib_meta.prelude.free_functions`
/// + `stdlib_meta.prelude.types` so user code can call them
///   without an explicit `use std::module::name;` directive.
///
/// Without this, prelude entries declared in
/// `axle_stdlib/axle/prelude.toml` would be visible only as
/// metadata — sema's identifier resolver wouldn't find them and
/// every `cwd()` / `pid()` call site would surface as
/// `undefined variable`. The 5 hardcoded builtins (print /
/// println / exit / sleep / now) bypass this path because they
/// live in `axle_hir::builtins::BUILTIN_NAMES`; everything else
/// — including the new `std/process` exports — has to flow
/// through here.
pub(super) fn synthesize_prelude(ctx: &mut LowerCtx) {
    let span = axle_diagnostics::Span::Source(axle_diagnostics::SourceSpan::new(
        axle_diagnostics::SourceId::ANONYMOUS,
        0,
        0,
    ));
    // Snapshot the names so we can iterate without holding a
    // borrow on `ctx.stdlib_meta`.
    let free_fns: Vec<String> = ctx
        .stdlib_meta
        .prelude
        .free_functions
        .keys()
        .cloned()
        .collect();
    for name in free_fns {
        stdlib_class::synthesize(ctx, &name, span);
    }
    // Auto-synthesise every class listed under `[builtin_classes]`
    // in the prelude. The list is the canonical source of "what
    // does the compiler treat as a built-in class" — sema doesn't
    // know any class names directly. Adding a class to the toml
    // is enough to make it reachable bare-name AND give its
    // builtin-named methods (print / println / …) the typed-
    // variadic dispatch path.
    let builtin_classes: Vec<String> = ctx
        .stdlib_meta
        .prelude
        .builtin_classes
        .keys()
        .cloned()
        .collect();
    for name in builtin_classes {
        stdlib_class::synthesize(ctx, &name, span);
    }
    // Exception hierarchy + the rest of the stdlib types reach
    // user code via lazy synthesis at the point of first
    // reference — `class MyError extends Exception` triggers
    // `lower_class_inheritance` → `synthesize`, and
    // `throws X` / `catch (X e)` triggers the same path through
    // the type resolver (`types::ResolveCtx::resolve_named` →
    // `resolve_unknown_named` → `synthesize` when the name
    // matches a stdlib class metadata entry).
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;

    #[test]
    fn build_hir_returns_empty_program_for_empty_ast() {
        let ast = Program::empty(Span::dummy());
        let hir = build_hir_with_opts(&ast, AnalyzeOptions::default())
            .expect("empty program should not error");
        assert!(hir.functions.is_empty());
        assert!(hir.types.is_empty());
        assert!(hir.lambdas.is_empty());
    }
}
