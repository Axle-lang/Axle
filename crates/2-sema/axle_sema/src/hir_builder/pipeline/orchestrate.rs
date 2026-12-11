//! `SemaPipeline` — the driver of a whole sema run: lowering, then the four
//! pass tables.
//!
//! One method per phase. The driver
//! [`SemaPipeline::run_recovering`] encodes the phase ordering, the two
//! `errors.is_empty()` gates, and always returns the lowered HIR (even on
//! error) for tooling; [`SemaPipeline::run`] wraps it into the strict
//! `Result` the codegen path consumes. The blocking-check sequence is
//! delegated to [`super::checks_schedule`], which holds its order as
//! declarative data validated at schedule construction in every build
//! profile.

use std::collections::HashMap;
use std::mem;
use std::rc::Rc;

use axle_ast::Program;
use axle_common::{timed, Profiler};
use axle_hir::{CrateId, HirProgram};

use super::support::{sort_errors, CrateFront};
use super::whole_order;
use crate::hir_analyses::crate_symbols::CrateSymbols;
use crate::hir_builder::LowerCtx;
use crate::hir_passes::pipeline::{PipelineConfig, TransformsToggle};
use crate::pass::report::report_mandatory_transform;
use crate::SemanticError;

/// Owns the lowering context + derived config and threads them
/// through the named phases via `&mut self`, so individual stages
/// don't re-pass `&mut ctx.program, &mut errors` at every call.
pub(crate) struct SemaPipeline<'a> {
    /// Field visibility is `pub(super)`: the front half of the pipeline
    /// (per-crate lowering, [`super::front`]) is an `impl` block in a
    /// sibling module and reads/writes the same carrier.
    pub(super) ctx: LowerCtx,
    pub(super) cfg: PipelineConfig,
    /// Crates to lower, dependency-first. One entry on the single-crate
    /// path; N on the workspace path.
    pub(super) crates: Vec<CrateFront<'a>>,
    /// `true` for a workspace build (≥1 declared crate boundary): enables
    /// the base/local view split and per-crate export recording. `false` keeps the single-crate behaviour
    /// byte-for-byte.
    pub(super) multi: bool,
    /// The build's entry crate (the root `bin`): the crate whose bodies are
    /// judged whole when the unreached ones are dropped.
    pub(super) root_bin: CrateId,
    /// Drained from `ctx` once lowering finishes, then carried through
    /// the late phases. Kept separate from `ctx` so those phases can
    /// hold `&mut ctx.program` and `&mut errors` simultaneously.
    pub(super) errors: Vec<SemanticError>,
    /// Pass profiler, threaded to the transform / analysis drivers so
    /// each sub-pass records its own timing + RSS. `None` on every
    /// path but `axle build --verbose` (zero overhead then).
    pub(super) prof: Option<&'a Profiler>,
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
        // `optional_passes` is read apart from the preset: the editor's
        // exclusions keep source shapes and are not an optimisation budget, so
        // an editor run at the floor wants both.
        let mut cfg = match (
            ctx.opts.emits_code(),
            ctx.opts.optional_passes.are_enabled(),
        ) {
            (true, true) => PipelineConfig::full(),
            (true, false) => PipelineConfig::floor(),
            (false, _) => PipelineConfig::for_lsp(),
        };
        if !ctx.opts.optional_passes.are_enabled() {
            cfg.transforms = TransformsToggle::floor();
        }
        // The editor path leaves this `None` and keeps the baseline lanes.
        cfg.simd_capabilities = ctx.opts.simd_capabilities;
        cfg.crate_symbols = match multi {
            true => Some(Rc::new(CrateSymbols {
                names: crate_names,
                entry: root_bin,
            })),
            false => None,
        };
        // A mandatory transform is not a comparison knob, so the request is
        // reported, not granted.
        let mut errors = Vec::new();
        for t in &ctx.opts.disabled_transforms {
            if let Err(refused) = cfg.transforms.try_disable(*t) {
                report_mandatory_transform(&mut errors, &refused);
            }
        }
        Self {
            ctx,
            cfg,
            crates,
            multi,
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
        // Before any table runs: is the order they will run in well-formed as one sequence?
        // Each table validates itself at construction, which says nothing about the two global
        // tier rules — "no optional pass before a verifier" is vacuous inside a table holding
        // no verifier. Computed once per process (`whole_order::verdict`).
        whole_order::report_if_invalid(&mut self.errors);
        timed(prof, "lower", 1, || self.lower_all_crates());
        timed(prof, "freeze", 1, || self.freeze());
        // Append rather than assign: an assignment discards the whole-order
        // findings `report_if_invalid` pushed into this same vector above.
        self.errors.extend(self.ctx.take_errors());

        if self.errors.is_empty() {
            self.run_on_clean_program();
        }
        sort_errors(&mut self.errors);
        let errors = mem::take(&mut self.errors);
        (self.ctx.program, errors)
    }
}
