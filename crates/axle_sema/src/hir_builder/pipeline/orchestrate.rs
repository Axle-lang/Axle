//! `SemaPipeline` — the named-stage orchestrator for AST → HIR.
//!
//! One method per phase, each under 40 lines. The driver `run()`
//! encodes the phase ordering, the two `errors.is_empty()` gates, and
//! the early-return. The blocking-check sequence is delegated to
//! [`super::checks_run`], which holds its order as declarative data
//! verified by a debug topological assert.

use crate::hir_builder::{passes, synth_dtor, synthesis, LowerCtx};
use crate::hir_passes::pipeline::PipelineConfig;
use crate::{hir_analyses as analysis, hir_passes as transforms, SemanticError};
use axle_ast::Program;
use axle_common::{timed, Profiler};
use axle_hir::HirProgram;

use super::checks_run::{run_blocking_checks, CheckFlags};

/// Owns the lowering context + derived config and threads them
/// through the named phases via `&mut self`, so individual stages
/// don't re-pass `&mut ctx.program, &mut errors` at every call.
pub(crate) struct SemaPipeline<'a> {
    ctx: LowerCtx,
    cfg: PipelineConfig,
    ast: &'a Program,
    /// Drained from `ctx` once lowering finishes, then carried through
    /// the late phases. Kept separate from `ctx` so those phases can
    /// hold `&mut ctx.program` and `&mut errors` simultaneously.
    errors: Vec<SemanticError>,
    /// Pass profiler, threaded to the transform / analysis drivers so
    /// each sub-pass records its own timing + RSS. `None` on every
    /// path but `axle build --verbose` (zero overhead then).
    prof: Option<&'a Profiler>,
}

impl<'a> SemaPipeline<'a> {
    pub(crate) fn new(ast: &'a Program, ctx: LowerCtx, prof: Option<&'a Profiler>) -> Self {
        // LSP / hover paths flip `inline_trivial` off so `Call` shapes
        // survive for signature-help; `for_lsp()` also disables
        // DCE / peephole / strength-reduce, which rewrite or remove
        // expressions the LSP span index relies on.
        let cfg = if ctx.inline_trivial {
            PipelineConfig::for_opt_level(0)
        } else {
            PipelineConfig::for_lsp()
        };
        Self {
            ctx,
            cfg,
            ast,
            errors: Vec::new(),
            prof,
        }
    }

    /// Drive the full pipeline: name registration always runs; the
    /// optimise / check / analyse phases run only when the pre-pass
    /// left no errors; diagnostics are sorted on every exit path.
    pub(crate) fn run(mut self) -> Result<HirProgram, Vec<SemanticError>> {
        let prof = self.prof;
        timed(prof, "synthesize", 1, || self.synthesize());
        timed(prof, "register-names", 1, || self.register_names());
        timed(prof, "lower-bodies", 1, || self.lower_bodies());
        timed(prof, "freeze", 1, || self.freeze());
        self.errors = self.ctx.take_errors();

        if self.errors.is_empty() {
            timed(prof, "synth-destructors", 1, || {
                self.synthesize_destructors()
            });
            self.run_pre_check();
            // Mark which user functions transfer ownership of a built string
            // to their caller. Must precede both `materialize-temps` (which
            // hoists such a call out of a concat) and `ffi_string_ownership`
            // (which frees a local bound to one). Computed on the original
            // HIR — materialising temps never changes a return-path's shape.
            timed(self.prof, "returns-owned-string", 1, || {
                crate::hir_analyses::returns_owned_string::compute(&mut self.ctx.program)
            });
            self.ctx.program.analyses_run.returns_owned_string = true;
            // Hoist nested owned-string temporaries into named bindings
            // before the cleanup passes run, so the FFI-string ownership
            // analysis frees them instead of leaking the temporary. Pure
            // structural rewrite — must precede `run_blocking_checks`
            // (drop-insertion) and `run_analyses` (ffi_string_ownership).
            timed(self.prof, "materialize-temps", 1, || {
                transforms::materialize_temps::run(&mut self.ctx.program)
            });
            self.run_blocking_checks();
            // FFI-string ownership MUST run before async lowering: it
            // matches `let x : String = <native call>`, but lowering rewrites
            // that into a frame-field store the matcher can't see. Flagging
            // the locals here lets `async_lowering` record which frame fields
            // own a string so the coroutine frees them at completion / cancel
            // (otherwise every owned string in an `async fn` leaks).
            self.run_ffi_string_ownership();
            self.lower_async();
            self.run_post_check();
            self.run_analyses();
            self.assert_invariants();
            if self.errors.is_empty() {
                return Ok(self.ctx.program);
            }
        }
        sort_errors(&mut self.errors);
        Err(self.errors)
    }

    /// Prelude / explicit-`use` / `extends`-base synthesis. Runs first
    /// so the ids it allocates take slots `0..N` before
    /// `preregister_ids` reserves user ids from `len()`.
    fn synthesize(&mut self) {
        synthesis::synthesize_prelude(&mut self.ctx);
        synthesis::synthesize_imports(&mut self.ctx, self.ast);
        synthesis::synthesize_user_class_bases(&mut self.ctx, self.ast);
    }

    /// Pre-pass name registration: assign every `TypeId` / `FunctionId`
    /// without walking bodies.
    fn register_names(&mut self) {
        passes::preregister_ids(&mut self.ctx, self.ast);
        passes::preregister_signatures(&mut self.ctx, self.ast);
        // Record every user class's flattened field layout in base-first
        // order so a subclass declared before its base still resolves
        // inherited field access during body lowering (pass 3).
        passes::preregister_field_layouts(&mut self.ctx, self.ast);
    }

    /// Conversion pass: lower each declaration body to HIR (may
    /// register nested-function names discovered in bodies).
    fn lower_bodies(&mut self) {
        passes::lower_declarations(&mut self.ctx, self.ast);
    }

    /// Freeze the name → id tables (Phase 2 must not mutate them) and
    /// publish the node-id high-water mark onto the program so
    /// id-minting passes continue from the same counter.
    fn freeze(&mut self) {
        self.ctx.naming.ids.freeze();
        let next = self.ctx.next_hir_node_id();
        self.ctx.program.next_node_id = next;
    }

    /// Synthesise a field-freeing destructor for every class that owns
    /// heap fields (`T[]` / `Shared<U>`) but declares none. Runs after
    /// `freeze` — the appended functions take fresh `FunctionId`s, so
    /// no existing id shifts — and before `run_pre_check`, whose escape
    /// promotion and the later drop passes read the destructor registry.
    fn synthesize_destructors(&mut self) {
        synth_dtor::run(&mut self.ctx.program);
    }

    /// Phase A + B (allocation half): const-fold + peephole + escape
    /// promotion. None invent ownership edges, so they precede the
    /// safety walkers; escape promotion produces the storage shape the
    /// walkers analyse.
    fn run_pre_check(&mut self) {
        let prof = self.prof;
        timed(prof, "pre-check", 1, || {
            transforms::pipeline::run_pre_check(&mut self.ctx.program, &self.cfg, prof);
        });
    }

    /// The ordered blocking checks + interleaved mutating transforms.
    /// Order + preconditions live in [`super::checks_run`].
    fn run_blocking_checks(&mut self) {
        let flags = CheckFlags {
            require_main: self.ctx.require_main,
            is_stdlib_module: self.ctx.is_stdlib_module,
        };
        let prof = self.prof;
        timed(prof, "blocking-checks", 1, || {
            run_blocking_checks(&mut self.ctx.program, &mut self.errors, &flags, prof);
        });
    }

    /// Rewrite every `async fn` into its coroutine state machine and
    /// every call to one into a `CoroCreate`. Sits after the blocking
    /// checks (they must see the natural bodies — drop insertion's
    /// cleanups then travel through the frame rewrite) and before the
    /// post-check transforms (`slot_class` must annotate the final
    /// machine shape). Skipped when a blocking check errored, and on
    /// the LSP path (hover wants source-shaped HIR; the LSP never
    /// codegens).
    fn lower_async(&mut self) {
        if self.errors.is_empty() && self.ctx.inline_trivial {
            transforms::async_lowering::run(&mut self.ctx.program);
        }
    }

    /// Stamp `HirLocal::owns_ffi_string` before async lowering, so the
    /// coroutine-frame rewrite can record which fields own a string and
    /// free them on the runtime's frame-teardown paths. Runs unconditionally
    /// (a read-only walk, like every `analysis::run_all` pass) so the
    /// `assert_analyses_ran` invariant holds even on the error path.
    fn run_ffi_string_ownership(&mut self) {
        crate::hir_analyses::ffi_string_ownership::compute(&mut self.ctx.program);
        self.ctx.program.analyses_run.ffi_string_ownership = true;
    }

    /// Phase B (inlining half) + Phase F. Runs after the safety
    /// walkers so an inlined body can't surface consume / borrow
    /// patterns the original `Call` shape hid; slot-class annotation
    /// runs last on the final post-inline shape.
    fn run_post_check(&mut self) {
        let prof = self.prof;
        timed(prof, "post-check", 1, || {
            transforms::pipeline::run_post_check(&mut self.ctx.program, &self.cfg, prof);
        });
    }

    /// Every read-only analysis. The per-pass order + `analyses_run`
    /// bookkeeping live in `analysis::run_all`.
    fn run_analyses(&mut self) {
        let prof = self.prof;
        timed(prof, "analyses", 1, || {
            analysis::run_all(&mut self.ctx.program, prof);
        });
    }

    /// Debug-only post-conditions: well-formedness, all analyses ran,
    /// reference validity.
    fn assert_invariants(&self) {
        #[cfg(debug_assertions)]
        {
            self.ctx.program.assert_well_formed();
            self.ctx.program.assert_analyses_ran();
            self.ctx.program.validate_references();
        }
    }
}

/// Stable sort by `(span.start, code)` so the diagnostic order is
/// deterministic across pass reshuffles — LSP / CLI consumers and
/// tests can rely on it matching source order.
pub(crate) fn sort_errors(errors: &mut [SemanticError]) {
    errors.sort_by_key(|e| (e.span.start(), e.code as u32));
}
