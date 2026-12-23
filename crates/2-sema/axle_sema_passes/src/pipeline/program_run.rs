//! The pass pipeline over a program the lowering left clean: the four tables
//! and the steps between them, in the one order they run.
//!
//! Entry: a typed `HirProgram` with frozen name tables and an empty error
//! list. Exit: either the full stamped HIR, or an error list from a blocking
//! check that stopped the mutating phases (they assume the invariants those
//! checks establish). The order is load-bearing; each step names what pins its
//! place.

use std::rc::Rc;

use axle_common::{timed, Profiler, SimdCapabilities};

use axle_hir::program::HirProgram;

use axle_sema_core::options::{EntryPoint, OptionalPasses, TrivialInlining, UnreachedBodies};

use super::checks_schedule::{run_blocking_checks, CheckFlags};
use crate::hir_analyses::crate_symbols::CrateSymbols;
use crate::hir_passes::config::{PipelineConfig, TransformsToggle};
use crate::hir_passes::reach::Roots;
use crate::pass::report::report_mandatory_transform;
use crate::{
    hir_analyses as analyses, hir_checks as checks, hir_passes as transforms, SemanticError,
    Transform,
};

/// What the caller asked of the tables, independent of the program they run on.
#[derive(Debug, Clone)]
pub struct RunRequest {
    /// Whether a program without a top-level `main` is an error.
    pub entry_point: EntryPoint,
    /// The program is a stdlib module: it may name what a user program may not,
    /// and its declarers live in other units.
    pub is_stdlib_module: bool,
    /// What becomes of a body the entry point cannot reach.
    pub unreached_bodies: UnreachedBodies,
    /// Off for the editor, which wants source-shaped HIR and emits no code.
    pub trivial_inlining: TrivialInlining,
    /// Whether the optional transforms and analyses run at all.
    pub optional_passes: OptionalPasses,
    /// What the code being emitted executes.
    pub simd_capabilities: SimdCapabilities,
    /// Transforms the caller asked to run without.
    pub disabled_transforms: Vec<Transform>,
    /// The crates of a workspace build and its entry crate; `None` for a build
    /// of one crate.
    pub crate_symbols: Option<Rc<CrateSymbols>>,
}

impl RunRequest {
    /// `true` when the HIR is bound for codegen, `false` on the editor path.
    ///
    /// The editor preset is the one caller that disables trivial inlining and
    /// never emits code, and it wants source-shaped HIR: `Call` nodes for
    /// signature help, no coroutine frames. The passes that reshape a program
    /// only for codegen's benefit key on this answer, not on the optimisation
    /// knob that happens to carry it.
    fn emits_code(&self) -> bool {
        self.trivial_inlining.is_enabled()
    }

    /// The transform configuration this request selects.
    ///
    /// A request to leave out a mandatory transform is reported into `errors`
    /// and not granted: no reading of the HIR is correct without it.
    #[must_use]
    pub fn config(&self, errors: &mut Vec<SemanticError>) -> PipelineConfig {
        // `optional_passes` is read apart from the preset: the editor's
        // exclusions keep source shapes and are not an optimisation budget, so
        // an editor run at the floor wants both.
        let mut cfg = match (self.emits_code(), self.optional_passes.are_enabled()) {
            (true, true) => PipelineConfig::full(),
            (true, false) => PipelineConfig::floor(),
            (false, _) => PipelineConfig::for_lsp(),
        };
        if !self.optional_passes.are_enabled() {
            cfg.transforms = TransformsToggle::floor();
        }
        cfg.simd_capabilities = self.simd_capabilities;
        cfg.crate_symbols = self.crate_symbols.clone();
        for t in &self.disabled_transforms {
            if let Err(refused) = cfg.transforms.try_disable(*t) {
                report_mandatory_transform(errors, &refused);
            }
        }
        cfg
    }
}

/// One run of the tables over one program.
pub struct ProgramRun<'a> {
    /// The program the lowering produced, rewritten and stamped in place.
    pub program: &'a mut HirProgram,
    /// Empty on entry; every refusal of the run is pushed here.
    pub errors: &'a mut Vec<SemanticError>,
    /// What the caller asked for.
    pub request: &'a RunRequest,
    /// The configuration [`RunRequest::config`] derived from it.
    pub config: &'a PipelineConfig,
    /// Per-pass timing, on a verbose build only.
    pub profiler: Option<&'a Profiler>,
}

impl ProgramRun<'_> {
    /// Run the whole sequence.
    ///
    /// The gates are here: the error list is re-tested after the blocking
    /// checks and after each later step that can refuse (the coroutine
    /// rewrite, the reach pruning, the post-check transforms), so a step never
    /// runs on a program an earlier one has already refused.
    pub fn run(mut self) {
        self.run_pre_check();
        self.program.is_stdlib_build = self.request.is_stdlib_module;
        self.program
            .set_planned_simd(self.request.simd_capabilities);
        self.drop_unjudged_bodies();
        self.run_blocking_checks();
        self.drop_clone_echoes();

        if self.has_refusals() {
            return;
        }
        self.run_owned_string_elems();
        self.drop_unemittable_bodies();

        let steps_that_can_refuse: [fn(&mut Self); 3] = [
            Self::lower_async,
            Self::drop_unreached_bodies,
            Self::run_post_check,
        ];
        for step in steps_that_can_refuse {
            step(&mut self);
            if self.has_refusals() {
                return;
            }
        }
        self.run_analyses();
        self.assert_invariants();
        self.run_value_trait_check();
    }

    /// `true` once any step of the run has pushed a refusal.
    fn has_refusals(&self) -> bool {
        !self.errors.is_empty()
    }

    /// What each launch runs, what the lowered program is made of (destructors, bound calls, shared
    /// classes, link symbols), then const-fold, peephole, escape promotion and
    /// the `string` hand-overs. None moves or shares a value the source did
    /// not, so they precede the safety walkers; escape promotion produces the
    /// storage shape the walkers analyse.
    fn run_pre_check(&mut self) {
        let prof = self.profiler;
        timed(prof, "pre-check", 1, || {
            transforms::transforms_schedule::run_pre_check(
                self.program,
                self.config,
                prof,
                self.errors,
            );
        });
    }

    /// Keep one of each diagnostic reported twice at the same place in the
    /// same words.
    ///
    /// A machine clone is judged beside the function it was cut from, and a
    /// fault of the body they share is found in both, at the same span. A
    /// diagnostic that names a called clone names its natural function
    /// (`user_facing_callee`), so the two reports read alike.
    fn drop_clone_echoes(&mut self) {
        let mut kept: Vec<SemanticError> = Vec::with_capacity(self.errors.len());
        for error in self.errors.drain(..) {
            let echoed = kept.iter().any(|seen| {
                seen.code == error.code && seen.span == error.span && seen.message == error.message
            });
            if !echoed {
                kept.push(error);
            }
        }
        *self.errors = kept;
    }

    /// The ordered blocking checks and their interleaved mutating transforms;
    /// the order lives in [`super::checks_schedule`].
    fn run_blocking_checks(&mut self) {
        let flags = CheckFlags {
            entry_point: self.request.entry_point,
            is_stdlib_module: self.request.is_stdlib_module,
        };
        let prof = self.profiler;
        timed(prof, "blocking-checks", 1, || {
            run_blocking_checks(self.program, self.errors, &flags, prof);
        });
    }

    /// Drop, before the blocking checks, the bodies they are not asked to
    /// judge: a dependency's, when neither the entry nor the crate being
    /// built reaches them. The checks and the transforms interleaved with
    /// them then walk the program and not its dependencies.
    ///
    /// After the pre-check table, whose rows are the last to mint a call to a
    /// body nothing called before (`upsert_idiom` names a container's role
    /// methods, `array_idioms` a bulk helper), so the closure sees every edge
    /// they add. A build of one crate has no dependency body: the built crate
    /// is judged whole.
    fn drop_unjudged_bodies(&mut self) {
        let roots = match self.request.unreached_bodies {
            UnreachedBodies::Kept => return,
            UnreachedBodies::Dropped => match &self.request.crate_symbols {
                None => return,
                Some(workspace) => Roots::EnteredOrDeclaredIn(workspace.entry),
            },
            UnreachedBodies::DroppedBeforeChecks => Roots::Entered,
        };
        let prof = self.profiler;
        timed(prof, "reach-unjudged", 1, || {
            transforms::reach::drop_unjudged(self.program, roots);
        });
    }

    /// Drop the bodies the entry point cannot reach, so the optional
    /// transforms, the analyses and codegen walk the program and not its
    /// dependencies.
    ///
    /// After the blocking checks, which judge every body of the crate being
    /// built, and after the coroutine rewrite, so the machines it mints are
    /// reached through their creation sites. Only where the driver asked for
    /// it: a binary, which would not contain them, and never a dump or a
    /// check, which shows a function whether or not anything calls it.
    fn drop_unreached_bodies(&mut self) {
        match self.request.unreached_bodies {
            UnreachedBodies::Kept => {}
            UnreachedBodies::Dropped | UnreachedBodies::DroppedBeforeChecks => {
                let prof = self.profiler;
                timed(prof, "reach", 1, || {
                    transforms::reach::run(self.program, self.errors);
                });
            }
        }
    }

    /// Strip to a declaration every carried library body that applies an
    /// operation to a value without a word (`hir_checks::carried_element_ops`).
    ///
    /// After the blocking checks, which refused every user call into one, and
    /// in every build: a dump keeps unreached bodies, but no build may hand
    /// codegen a body it cannot lower.
    fn drop_unemittable_bodies(&mut self) {
        transforms::reach::drop_unemittable(self.program);
    }

    /// Rewrite every `async fn` into its coroutine state machine and every call
    /// to one into a `CoroCreate`.
    ///
    /// After the blocking checks, which must see the natural bodies so drop
    /// insertion's cleanups travel through the frame rewrite; before the
    /// post-check transforms, so `slot_class` annotates the final machine shape.
    ///
    /// Skipped when no code is emitted: the editor wants source-shaped HIR.
    fn lower_async(&mut self) {
        if self.request.emits_code() {
            transforms::async_lowering::run(self.program, self.errors);
        }
    }

    /// Upgrade a local `string[]`'s scope-exit release into a per-slot free
    /// wherever this scope alone owns the payloads.
    ///
    /// It reads the release statement `drop_insertion` emitted and the
    /// ownership verdict `returns_owned_string` computed, so no earlier point
    /// works; it precedes [`Self::lower_async`], which erases the natural
    /// `let` shape it matches.
    ///
    /// Behind the empty-errors gate because it rewrites.
    fn run_owned_string_elems(&mut self) {
        transforms::string_array_release::run(self.program);
    }

    /// Inlining and slot-class annotation. After the safety walkers, so an
    /// inlined body cannot surface consume / borrow patterns the original call
    /// hid; slot classes are last, on the final shape.
    fn run_post_check(&mut self) {
        let prof = self.profiler;
        timed(prof, "post-check", 1, || {
            transforms::transforms_schedule::run_post_check(
                self.program,
                self.config,
                prof,
                self.errors,
            );
        });
    }

    /// Every read-only analysis; their order and bookkeeping live in
    /// `hir_analyses::run_all`.
    fn run_analyses(&mut self) {
        let prof = self.profiler;
        timed(prof, "analyses", 1, || {
            analyses::run_all(
                self.program,
                self.request.optional_passes.are_enabled(),
                prof,
                self.errors,
            );
        });
    }

    /// The trait-shape refusals, two of them gated.
    ///
    /// E0605 (a trait that no class declares used as a value type) and E0709 (a
    /// trait-typed field holding a class declarer) need the whole
    /// declarer surface, so they run only on a full user compilation; the
    /// editor and stdlib paths see declarers that live in another unit. Both
    /// read `trait_dispatch_rows` / `trait_box_rows`, hence after
    /// [`Self::run_analyses`].
    ///
    /// E0610 concludes from a presence, not an absence, so a partial view
    /// cannot make it wrong and it runs always.
    fn run_value_trait_check(&mut self) {
        if self.request.entry_point.is_required() && !self.request.is_stdlib_module {
            checks::value_trait_use::check(self.program, self.errors);
            checks::trait_field_gate::check(self.program, self.errors);
        }
        checks::trait_handle_dispatch::check(self.program, self.errors);
    }

    /// Debug-only post-conditions: well-formedness, every analysis ran,
    /// references valid.
    fn assert_invariants(&self) {
        #[cfg(debug_assertions)]
        {
            self.program.assert_well_formed();
            self.program.assert_bodies_hold_no_placeholder();
            self.program.assert_analyses_ran();
            self.program.validate_references();
        }
    }
}
