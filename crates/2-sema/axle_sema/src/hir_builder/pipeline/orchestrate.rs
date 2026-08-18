//! `SemaPipeline` — the named-stage orchestrator for AST → HIR.
//!
//! One method per phase, each under 40 lines. The driver
//! [`SemaPipeline::run_recovering`] encodes the phase ordering, the two
//! `errors.is_empty()` gates, and always returns the lowered HIR (even on
//! error) for tooling; [`SemaPipeline::run`] wraps it into the strict
//! `Result` the codegen path consumes. The blocking-check sequence is
//! delegated to [`super::checks_schedule`], which holds its order as
//! declarative data validated at schedule construction in every build
//! profile.

use std::collections::HashMap;

use crate::hir_builder::{synth_dtor, LowerCtx};
use crate::hir_passes::pipeline::{PipelineConfig, TransformsToggle};
use crate::hir_shared::schedule_report::report_mandatory_transform;
use crate::{hir_analyses as analysis, hir_passes as transforms, SemanticError};
use axle_ast::Program;
use axle_common::{timed, Profiler};
use axle_hir::{CrateId, HirProgram};

use super::checks_schedule::{run_blocking_checks, CheckFlags};
use super::support::{sort_errors, CrateFront};

/// Owns the lowering context + derived config and threads them
/// through the named phases via `&mut self`, so individual stages
/// don't re-pass `&mut ctx.program, &mut errors` at every call.
pub(crate) struct SemaPipeline<'a> {
    /// Field visibility is `pub(super)`: the front half of the pipeline
    /// (per-crate lowering, [`super::front`]) is an `impl` block in a
    /// sibling module and reads/writes the same carrier.
    pub(super) ctx: LowerCtx,
    cfg: PipelineConfig,
    /// Crates to lower, dependency-first. One entry on the single-crate
    /// path; N on the workspace path.
    pub(super) crates: Vec<CrateFront<'a>>,
    /// `true` for a workspace build (≥1 declared crate boundary): enables
    /// the base/local view split, per-crate export recording, and
    /// crate-symbol mangling. `false` keeps the legacy single-crate
    /// behaviour byte-for-byte.
    pub(super) multi: bool,
    /// `CrateId` → package name, for crate-symbol mangling. Empty on the
    /// single-crate path.
    pub(super) crate_names: HashMap<CrateId, String>,
    /// The build's entry crate (the root `bin`). Its symbols stay
    /// unmangled; only dependency crates are crate-symbol-mangled.
    pub(super) root_bin: CrateId,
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
        //
        // `run_optional_passes` is the level (`-O0` clears it), and it is
        // read here rather than folded into `for_lsp` because the editor's
        // exclusions are about keeping source shapes, not about optimisation
        // budget: an LSP run at the floor wants both.
        let mut cfg = if ctx.inline_trivial {
            PipelineConfig::for_optional(ctx.run_optional_passes)
        } else {
            PipelineConfig::for_lsp()
        };
        if !ctx.run_optional_passes {
            cfg.transforms = TransformsToggle::floor();
        }
        // `auto_vectorize` picks its lane count from the target's widest
        // register; the LSP path leaves this `None` and keeps the baseline.
        cfg.simd_capabilities = ctx.simd_capabilities;
        // Requested by a caller comparing two compilations of one source. A
        // mandatory transform is not that kind of question — the program is not
        // correct without it — so the request is reported, not granted.
        let mut errors = Vec::new();
        for t in &ctx.disabled_transforms {
            if let Err(refused) = cfg.transforms.try_disable(*t) {
                report_mandatory_transform(&mut errors, &refused);
            }
        }
        Self {
            ctx,
            cfg,
            crates,
            multi,
            crate_names,
            root_bin,
            errors,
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
        // Before any table runs: is the order they will run in well-formed when
        // read as one sequence? Each table validates itself at construction, and
        // that says nothing about the two tier rules, which are global — "no
        // optional pass before a verifier" is vacuous inside a table holding no
        // verifier. Computed once per process (`whole_order::verdict`).
        super::whole_order::report_if_invalid(&mut self.errors);
        timed(prof, "register-names", 1, || self.lower_all_crates());
        timed(prof, "freeze", 1, || self.freeze());
        // Extend rather than assign: `report_if_invalid` above reports into this
        // same vector before any table runs, and an assignment here discarded it —
        // leaving the whole-order guard detected, reported and thrown away. Every
        // other site in this driver appends; this was the one that did not.
        self.errors.extend(self.ctx.take_errors());

        if self.errors.is_empty() {
            self.run_on_clean_program();
        }
        sort_errors(&mut self.errors);
        let errors = std::mem::take(&mut self.errors);
        (self.ctx.program, errors)
    }

    /// The post-lowering sequence that runs only when lowering produced a
    /// clean program (no errors). Order is load-bearing — the comments on
    /// each step pin why it sits where it does; keep the two internal gates
    /// (`self.multi` for workspace symbol stamping, and the inner
    /// `self.errors.is_empty()` re-check after the blocking checks) exactly
    /// where they are. Split out of `run_recovering` so the driver stays a
    /// short lower → freeze → gate → finish skeleton.
    fn run_on_clean_program(&mut self) {
        let prof = self.prof;
        // Synthesise a field-freeing destructor for every class that owns heap
        // fields (`T[]` / `Shared<U>`) but declares none. Runs after `freeze`
        // — the appended functions take fresh `FunctionId`s, so no existing id
        // shifts — and before `run_pre_check`, whose escape promotion and the
        // later drop passes read the destructor registry.
        //
        // It must also precede `stamp_crate_symbols`: mangling only rewrites
        // functions present when it runs, so stamping first leaves synthesised
        // dtors unmangled (`Foo::__dtor`) — two dependency crates with a
        // homonymous heap-field class then collide at link (or silently fuse
        // onto one dtor that frees the wrong layout).
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "synth-destructors",
            prof,
            synth_dtor::run,
        );
        // Retarget primitive-receiver `TraitMethod` calls left by generic
        // instantiation (`Caller<i32>`'s `item.mark()`) to the primitive's
        // static `impl Self` body (a primitive has no RTTI header for trait
        // dispatch). After instantiation (lowering), before the safety walkers.
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "prim-bound-dispatch",
            prof,
            transforms::prim_bound_dispatch::run,
        );
        if self.multi {
            timed(prof, "crate-symbols", 1, || self.stamp_crate_symbols());
        }
        self.run_pre_check();
        // Mark which user functions transfer ownership of a built string
        // to their caller. Must precede both `materialize-temps` (which
        // hoists such a call out of a concat) and `ffi_string_ownership`
        // (which frees a local bound to one). Computed on the original
        // HIR — materialising temps never changes a return-path's shape.
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "returns-owned-string",
            prof,
            analysis::returns_owned_string::compute,
        );
        // Fuse `let v = m.getOrDefault(k, d); m.put(k, f(v));` into one probe.
        // Must precede `container-acquire`: that pass is what inserts the key
        // copy at the `put` site, and running first means the `put` it sees is
        // already the one inside the miss arm — so the copy lands on the insert
        // path without this pass having to move anything.
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "upsert-idiom",
            prof,
            transforms::upsert_idiom::run,
        );
        // Decide, at each container-mutator call site, whether the `string`
        // argument's buffer can be handed over or must be copied. Must precede
        // `materialize-temps`: that pass binds nested temporaries to names, and
        // after it a fresh producer and a surviving name are both a `Local` —
        // the distinction this decision rests on is gone. Runs on the stamped
        // HIR, so instantiation (which marks the consuming parameters) is
        // already behind us.
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "container-acquire",
            prof,
            transforms::container_acquire::run,
        );
        // Hoist nested owned-string temporaries into named bindings
        // before the cleanup passes run, so the FFI-string ownership
        // analysis frees them instead of leaking the temporary. Pure
        // structural rewrite — must precede `run_blocking_checks`
        // (drop-insertion) and `run_analyses` (ffi_string_ownership).
        analysis::pass_watch::run_step(
            &mut self.ctx.program,
            "materialize-temps",
            prof,
            transforms::materialize_temps::run,
        );
        // The strict `!`/`?` error model is the contract for user
        // code; stdlib modules keep the transitional `throws`
        // spelling (and declare-only propagation) since their own
        // surface is the `throws`/`!` alias either way. An explicit
        // opt-in can still force it on (used by focused tests).
        self.ctx.program.strict_error_model =
            self.ctx.strict_error_model || !self.ctx.is_stdlib_module;
        self.ctx.program.is_stdlib_build = self.ctx.is_stdlib_module;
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
            self.run_owned_string_elems();
            self.lower_async();
            self.run_post_check();
            self.run_analyses();
            self.assert_invariants();
            self.run_value_trait_check();
        }
    }

    /// Freeze the name → id tables (Phase 2 must not mutate them) and
    /// publish the node-id high-water mark onto the program so
    /// id-minting passes continue from the same counter.
    fn freeze(&mut self) {
        self.ctx.naming.ids.freeze();
        let next = self.ctx.next_hir_node_id();
        self.ctx.program.set_node_id_watermark(next);
    }

    /// Phase A + B (allocation half): const-fold + peephole + escape
    /// promotion. None invent ownership edges, so they precede the
    /// safety walkers; escape promotion produces the storage shape the
    /// walkers analyse.
    fn run_pre_check(&mut self) {
        let prof = self.prof;
        timed(prof, "pre-check", 1, || {
            transforms::transforms_schedule::run_pre_check(
                &mut self.ctx.program,
                &self.cfg,
                prof,
                &mut self.errors,
            );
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
            transforms::async_lowering::run(&mut self.ctx.program, &mut self.errors);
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
        analysis::ffi_string_ownership::compute(&mut self.ctx.program);
    }

    /// Upgrade a local `string[]`'s scope-exit release into a per-slot free
    /// wherever this scope alone owns the payloads (else they leak — the
    /// array releases the pointer buffer and nothing walks the strings).
    ///
    /// Placed here for two reasons at once, and no earlier point satisfies
    /// both: `drop_insertion` (in the blocking checks) has already emitted
    /// the release statement this upgrades, and `returns_owned_string` has
    /// already run, so "is this store a fresh owner" is answerable. Before
    /// `lower_async` for the same reason the sibling scalar stamp is — an
    /// `async fn`'s natural body is still intact here, and the coroutine
    /// rewrite carries the cleanups into the frame teardown. Behind the
    /// empty-errors gate because it rewrites rather than reads.
    fn run_owned_string_elems(&mut self) {
        analysis::ffi_string_ownership::compute_array_elems(&mut self.ctx.program);
    }

    /// Phase B (inlining half) + Phase F. Runs after the safety
    /// walkers so an inlined body can't surface consume / borrow
    /// patterns the original `Call` shape hid; slot-class annotation
    /// runs last on the final post-inline shape.
    fn run_post_check(&mut self) {
        let prof = self.prof;
        timed(prof, "post-check", 1, || {
            transforms::transforms_schedule::run_post_check(
                &mut self.ctx.program,
                &self.cfg,
                prof,
                &mut self.errors,
            );
        });
    }

    /// Every read-only analysis. The per-pass order + `analyses_run`
    /// bookkeeping live in `analysis::run_all`.
    fn run_analyses(&mut self) {
        let prof = self.prof;
        timed(prof, "analyses", 1, || {
            analysis::run_all(
                &mut self.ctx.program,
                self.ctx.run_optional_passes,
                prof,
                &mut self.errors,
            );
        });
    }

    /// E0605 (a trait with no implementors used as a value type) and E0709 (a
    /// trait-typed field holding a genuine class implementer, not fully
    /// lowered) — both gated off the LSP/stdlib paths, where implementors
    /// legitimately live in another unit and no codegen runs. Both read the
    /// analyses' `trait_dispatch_rows` / `trait_box_rows`, so they run here after
    /// `run_analyses`. E0605 covers the zero-implementor field; E0709 the
    /// class-implementer field (a boxed value field, §5.11.5, is left to
    /// compile). See `hir_checks::{value_trait_use, trait_field_gate}`.
    fn run_value_trait_check(&mut self) {
        if self.ctx.require_main && !self.ctx.is_stdlib_module {
            crate::hir_checks::value_trait_use::check(&self.ctx.program, &mut self.errors);
            crate::hir_checks::trait_field_gate::check(&self.ctx.program, &mut self.errors);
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
