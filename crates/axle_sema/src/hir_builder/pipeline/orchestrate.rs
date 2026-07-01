//! `SemaPipeline` — the named-stage orchestrator for AST → HIR.
//!
//! One method per phase, each under 40 lines. The driver
//! [`SemaPipeline::run_recovering`] encodes the phase ordering, the two
//! `errors.is_empty()` gates, and always returns the lowered HIR (even on
//! error) for tooling; [`SemaPipeline::run`] wraps it into the strict
//! `Result` the codegen path consumes. The blocking-check sequence is
//! delegated to [`super::checks_schedule`], which holds its order as
//! declarative data verified by a debug topological assert.

use std::collections::HashMap;

use crate::hir_builder::exports::CrateExports;
use crate::hir_builder::{passes, synth_dtor, synthesis, LowerCtx};
use crate::hir_passes::pipeline::PipelineConfig;
use crate::{hir_analyses as analysis, hir_passes as transforms, SemanticError};
use axle_ast::{DeclarationKind, Program, Visibility};
use axle_common::{timed, Profiler};
use axle_hir::{CrateId, HirProgram};

use super::checks_schedule::{run_blocking_checks, CheckFlags};
use super::support::{sort_errors, type_decl_name, CrateFront};

/// Owns the lowering context + derived config and threads them
/// through the named phases via `&mut self`, so individual stages
/// don't re-pass `&mut ctx.program, &mut errors` at every call.
pub(crate) struct SemaPipeline<'a> {
    ctx: LowerCtx,
    cfg: PipelineConfig,
    /// Crates to lower, dependency-first. One entry on the single-crate
    /// path; N on the workspace path.
    crates: Vec<CrateFront<'a>>,
    /// `true` for a workspace build (≥1 declared crate boundary): enables
    /// the base/local view split, per-crate export recording, and
    /// crate-symbol mangling. `false` keeps the legacy single-crate
    /// behaviour byte-for-byte.
    multi: bool,
    /// `CrateId` → package name, for crate-symbol mangling. Empty on the
    /// single-crate path.
    crate_names: HashMap<CrateId, String>,
    /// The build's entry crate (the root `bin`). Its symbols stay
    /// unmangled; only dependency crates are crate-symbol-mangled.
    root_bin: CrateId,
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
        Self::build(
            vec![CrateFront {
                id: CrateId::ROOT,
                deps: Vec::new(),
                ast,
            }],
            false,
            HashMap::new(),
            CrateId::ROOT,
            ctx,
            prof,
        )
    }

    /// Construct the workspace pipeline: every crate's front-half is run
    /// in `crates` order (dependency-first), sharing one `ctx` / program
    /// / id-space. `crate_names` maps each id to its package name for
    /// symbol mangling; `root_bin` names the entry crate whose symbols
    /// stay unmangled.
    pub(crate) fn new_workspace(
        crates: Vec<CrateFront<'a>>,
        crate_names: HashMap<CrateId, String>,
        root_bin: CrateId,
        ctx: LowerCtx,
        prof: Option<&'a Profiler>,
    ) -> Self {
        Self::build(crates, true, crate_names, root_bin, ctx, prof)
    }

    fn build(
        crates: Vec<CrateFront<'a>>,
        multi: bool,
        crate_names: HashMap<CrateId, String>,
        root_bin: CrateId,
        ctx: LowerCtx,
        prof: Option<&'a Profiler>,
    ) -> Self {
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
            crates,
            multi,
            crate_names,
            root_bin,
            errors: Vec::new(),
            prof,
        }
    }

    /// Drive the full pipeline: name registration always runs. Two gates
    /// guard the rest — the optimise/escape half runs only when lowering
    /// left no errors, and the post-check transforms / analyses / debug
    /// invariant asserts run only when the blocking checks then left no
    /// errors. Diagnostics are sorted on every exit path.
    pub(crate) fn run(self) -> Result<HirProgram, Vec<SemanticError>> {
        let (program, errors) = self.run_recovering();
        if errors.is_empty() {
            Ok(program)
        } else {
            Err(errors)
        }
    }

    /// Like [`Self::run`] but **always** returns the lowered HIR, even when
    /// lowering or the blocking checks reported errors. The late codegen
    /// phases (async lowering, post-checks, analyses, invariant asserts)
    /// still run only on a clean program. Tooling — notably the LSP — uses
    /// this so hover / go-to-definition / completion keep working on a
    /// mid-edit file that doesn't yet compile (the returned HIR may carry
    /// `HirType::Error` nodes and lacks the late analysis stamps, which is
    /// fine for read-only IDE queries). Never call it on the
    /// codegen path: a non-empty error list means the HIR is not safe to
    /// lower to LLVM.
    pub(crate) fn run_recovering(mut self) -> (HirProgram, Vec<SemanticError>) {
        let prof = self.prof;
        timed(prof, "register-names", 1, || self.lower_all_crates());
        timed(prof, "freeze", 1, || self.freeze());
        self.errors = self.ctx.take_errors();

        if self.errors.is_empty() {
            // Destructor synthesis must precede `stamp_crate_symbols`: mangling
            // only rewrites functions present when it runs, so stamping first
            // leaves synthesised dtors unmangled (`Foo::__dtor`) — two dependency
            // crates with a homonymous heap-field class then collide at link (or
            // silently fuse onto one dtor that frees the wrong layout).
            timed(prof, "synth-destructors", 1, || {
                self.synthesize_destructors()
            });
            // Retarget primitive-receiver `TraitMethod` calls left by generic
            // instantiation (`Caller<i32>`'s `item.mark()`) to the primitive's
            // static `impl Self` body (a primitive has no RTTI header for trait
            // dispatch). After instantiation (lowering), before the safety walkers.
            timed(prof, "prim-bound-dispatch", 1, || {
                transforms::prim_bound_dispatch::run(&mut self.ctx.program)
            });
            if self.multi {
                timed(prof, "crate-symbols", 1, || self.stamp_crate_symbols());
            }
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
            // The strict `!`/`?` error model is the contract for user
            // code; stdlib modules keep the transitional `throws`
            // spelling (and declare-only propagation) since their own
            // surface is the `throws`/`!` alias either way. An explicit
            // opt-in can still force it on (used by focused tests).
            self.ctx.program.strict_error_model =
                self.ctx.strict_error_model || !self.ctx.is_stdlib_module;
            self.run_blocking_checks();
            // FFI-string ownership MUST run before async lowering: it matches
            // `let x : String = <native call>`, but lowering rewrites that into a
            // frame-field store the matcher can't see. Flagging the locals here
            // lets `async_lowering` free them at completion / cancel (else every
            // owned string in an `async fn` leaks). Read-only, so safe before the
            // post-check gate even on a HIR a blocking check has rejected.
            self.run_ffi_string_ownership();

            // Once a blocking check reports an error the HIR is known invalid:
            // the late phases assume invariants those checks establish, so they
            // run only when `self.errors` is empty — a rejected program would
            // waste work at best and trip a debug-assert at worst.
            if self.errors.is_empty() {
                self.lower_async();
                self.run_post_check();
                self.run_analyses();
                self.assert_invariants();
                self.run_value_trait_check();
            }
        }
        sort_errors(&mut self.errors);
        let errors = std::mem::take(&mut self.errors);
        (self.ctx.program, errors)
    }

    /// Synthesis + name registration + body lowering for every crate,
    /// dependency-first. The stdlib prelude is synthesised once into the
    /// shared `base` view; each crate's user names live in a fresh
    /// `local` view that is discarded before the next crate, so two
    /// crates' identically-named items never collide. A single-crate
    /// build runs the loop once with everything in `local` — byte-for-byte
    /// the legacy path.
    fn lower_all_crates(&mut self) {
        // Stdlib synthesis is shared across crates: route it into `base`.
        self.set_base(true);
        synthesis::synthesize_prelude(&mut self.ctx);
        self.set_base(false);

        let crates = std::mem::take(&mut self.crates);
        for cf in &crates {
            self.ctx.enter_crate(cf.id, &cf.deps);
            // `use` / `extends`-base synthesis pulls in stdlib symbols →
            // shared `base`; the crate's own names come next in `local`.
            self.set_base(true);
            synthesis::synthesize_imports(&mut self.ctx, cf.ast);
            synthesis::synthesize_user_class_bases(&mut self.ctx, cf.ast);
            self.set_base(false);

            self.register_names(cf.ast);
            if self.multi {
                self.record_exports(cf.ast, cf.id);
            }
            self.lower_bodies(cf.ast);

            if self.multi {
                self.ctx.naming.ids.clear_crate_view();
            }
        }
    }

    /// Toggle the IdTable's base/local routing — a no-op on the
    /// single-crate path (everything stays in `local`).
    fn set_base(&mut self, base: bool) {
        if self.multi {
            self.ctx.naming.ids.set_registering_base(base);
        }
    }

    /// Pre-pass name registration: assign every `TypeId` / `FunctionId`
    /// without walking bodies.
    fn register_names(&mut self, ast: &Program) {
        passes::preregister_ids(&mut self.ctx, ast);
        passes::preregister_signatures(&mut self.ctx, ast);
        // Record every user class's flattened field layout in base-first
        // order so a subclass declared before its base still resolves
        // inherited field access during body lowering (pass 3).
        passes::preregister_field_layouts(&mut self.ctx, ast);
        // Validate the inheritance graph once every class id is
        // registered, so the extends-Exception guard (E0001) and the
        // inheritance-cycle check (E0032) see the complete base chain
        // regardless of source declaration order.
        passes::check_inheritance(&mut self.ctx, ast);
    }

    /// Conversion pass: lower each declaration body to HIR (may
    /// register nested-function names discovered in bodies).
    fn lower_bodies(&mut self, ast: &Program) {
        passes::lower_declarations(&mut self.ctx, ast);
    }

    /// Snapshot one crate's `pub` (and private) top-level items into the
    /// workspace export table, so a dependent crate's `use <alias>::Item`
    /// can resolve against it. Reads the just-registered `local` IdTable;
    /// `Declaration.visibility` decides public vs private. Runs after
    /// `register_names`, before `lower_bodies` and the view is cleared.
    fn record_exports(&mut self, ast: &Program, id: CrateId) {
        let mut exports = CrateExports::default();
        for decl in crate::hir_builder::declaration_visitor::non_synthetic_declarations(ast) {
            let public = decl.visibility == Visibility::Public;
            match &decl.kind {
                DeclarationKind::Function(f) => {
                    if let Some(fid) = self.ctx.naming.ids.lookup_function(&f.name) {
                        if public {
                            exports.functions.insert(f.name.clone(), fid);
                        } else {
                            exports.private_functions.insert(f.name.clone());
                        }
                    }
                }
                DeclarationKind::Struct(_)
                | DeclarationKind::Class(_)
                | DeclarationKind::Trait(_)
                | DeclarationKind::Enum(_)
                | DeclarationKind::TypeAlias(_) => {
                    if let Some(name) = type_decl_name(&decl.kind) {
                        if let Some(tid) = self.ctx.naming.ids.lookup_type(name) {
                            if public {
                                exports.types.insert(name.to_string(), tid);
                            } else {
                                exports.private_types.insert(name.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.ctx.exports.set(id, exports);
    }

    /// Stamp a crate-mangled `link_name` on every dependency-crate
    /// function so two crates' identically-named items get distinct LLVM
    /// symbols. Only dependency crates are mangled: the entry bin
    /// ([`Self::root_bin`], including `main`) keeps its symbols, and a
    /// function that is native or already carries an `@link_name` (every
    /// stdlib binding) is left untouched. Runs after `synthesize_destructors`
    /// (so a synthesised dtor of a dependency-crate class — which carries
    /// that crate's `crate_id` — gets mangled like every other dependency
    /// symbol), writing only `program.functions`.
    fn stamp_crate_symbols(&mut self) {
        for f in &mut self.ctx.program.functions {
            if f.crate_id == self.root_bin || f.is_native || f.link_name.is_some() {
                continue;
            }
            if let Some(name) = self.crate_names.get(&f.crate_id) {
                f.link_name = Some(axle_common::abi::crate_symbol::mangle(name, &f.name));
            }
        }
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
    /// no existing id shifts — before `stamp_crate_symbols` so each
    /// synthesised dtor of a dependency-crate class is crate-mangled
    /// like its sibling methods, and before `run_pre_check`, whose escape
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
            transforms::transforms_schedule::run_pre_check(&mut self.ctx.program, &self.cfg, prof);
        });
    }

    /// The ordered blocking checks + interleaved mutating transforms.
    /// Order + preconditions live in [`super::checks_schedule`].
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
    /// machine shape). Skipped on the LSP path (`inline_trivial` off —
    /// hover wants source-shaped HIR; the LSP never codegens). The
    /// empty-errors precondition is the caller's inner `run` gate, so it
    /// is not re-tested here: this only runs when `self.errors` is
    /// already empty.
    fn lower_async(&mut self) {
        if self.ctx.inline_trivial {
            transforms::async_lowering::run(&mut self.ctx.program);
        }
    }

    /// Stamp `HirLocal::owns_ffi_string` before async lowering, so the
    /// coroutine-frame rewrite can record which fields own a string and
    /// free them on the runtime's frame-teardown paths. Runs before
    /// `lower_async` (and thus unconditionally relative to the post-check
    /// gate) because the matcher needs the natural `let x = <native call>`
    /// body shape that coroutine lowering rewrites away — the flag must be
    /// stamped on those natural bodies. The walk is read-only, so running
    /// it on a HIR a blocking check has rejected is safe.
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
            transforms::transforms_schedule::run_post_check(&mut self.ctx.program, &self.cfg, prof);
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

    /// E0605, gated off the LSP/stdlib paths (cross-unit implementors).
    /// Needs the analyses' `trait_vtables`; see `hir_checks::value_trait_use`.
    fn run_value_trait_check(&mut self) {
        if self.ctx.require_main && !self.ctx.is_stdlib_module {
            crate::hir_checks::value_trait_use::check(&self.ctx.program, &mut self.errors);
        }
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
