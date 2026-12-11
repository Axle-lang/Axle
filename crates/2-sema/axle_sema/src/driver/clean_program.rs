//! The late half of the pipeline: everything that runs once lowering left no
//! error, as the second `impl` of [`SemaPipeline`].
//!
//! Entry: the name tables are frozen and `self.errors` is empty. Exit: either
//! the full stamped HIR, or an error list from a blocking check that stopped the
//! mutating phases (they assume the invariants those checks establish). The
//! order is load-bearing; each step names what pins its place.

use axle_common::timed;

use super::checks_schedule::{run_blocking_checks, CheckFlags};
use super::orchestrate::SemaPipeline;
use crate::hir_builder::ctx::UnreachedBodies;
use crate::hir_passes::reach::Roots;
use crate::{hir_analyses as analyses, hir_checks as checks, hir_passes as transforms};

impl SemaPipeline<'_> {
    /// Run the post-lowering sequence on a program lowering left clean.
    ///
    /// One gate stays here: the `self.errors.is_empty()` re-test after the
    /// blocking checks, which guards the mutating phases.
    pub(super) fn run_on_clean_program(&mut self) {
        self.run_pre_check();
        self.ctx.program.is_stdlib_build = self.ctx.opts.is_stdlib_module;
        self.drop_unjudged_bodies();
        self.run_blocking_checks();

        if !self.errors.is_empty() {
            return;
        }
        self.run_owned_string_elems();
        self.drop_unemittable_bodies();
        self.lower_async();
        self.drop_unreached_bodies();
        self.run_post_check();
        self.run_analyses();
        self.assert_invariants();
        self.run_value_trait_check();
    }

    /// Freeze the name → id tables, which later phases must not mutate, and
    /// publish the node-id high-water mark so id-minting passes continue from
    /// the same counter.
    pub(super) fn freeze(&mut self) {
        self.ctx.naming.ids.freeze();
        let next = self.ctx.next_hir_node_id();
        self.ctx.program.set_node_id_watermark(next);
    }

    /// What the lowered program is made of (destructors, bound calls, shared
    /// classes, link symbols), then const-fold, peephole, escape promotion and
    /// the `string` hand-overs. None moves or shares a value the source did
    /// not, so they precede the safety walkers; escape promotion produces the
    /// storage shape the walkers analyse.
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

    /// The ordered blocking checks and their interleaved mutating transforms;
    /// the order lives in [`super::checks_schedule`].
    fn run_blocking_checks(&mut self) {
        let flags = CheckFlags {
            entry_point: self.ctx.opts.entry_point,
            is_stdlib_module: self.ctx.opts.is_stdlib_module,
        };
        let prof = self.prof;
        timed(prof, "blocking-checks", 1, || {
            run_blocking_checks(&mut self.ctx.program, &mut self.errors, &flags, prof);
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
        let roots = match self.ctx.opts.unreached_bodies {
            UnreachedBodies::Kept => return,
            UnreachedBodies::Dropped if !self.multi => return,
            UnreachedBodies::Dropped => Roots::EnteredOrDeclaredIn(self.root_bin),
            UnreachedBodies::DroppedBeforeChecks => Roots::Entered,
        };
        let prof = self.prof;
        timed(prof, "reach-unjudged", 1, || {
            transforms::reach::drop_unjudged(&mut self.ctx.program, roots);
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
        match self.ctx.opts.unreached_bodies {
            UnreachedBodies::Kept => {}
            UnreachedBodies::Dropped | UnreachedBodies::DroppedBeforeChecks => {
                let prof = self.prof;
                timed(prof, "reach", 1, || {
                    transforms::reach::run(&mut self.ctx.program, &mut self.errors);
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
        transforms::reach::drop_unemittable(&mut self.ctx.program);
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
        if self.ctx.opts.emits_code() {
            transforms::async_lowering::run(&mut self.ctx.program, &mut self.errors);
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
        transforms::string_array_release::run(&mut self.ctx.program);
    }

    /// Inlining and slot-class annotation. After the safety walkers, so an
    /// inlined body cannot surface consume / borrow patterns the original call
    /// hid; slot classes are last, on the final shape.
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

    /// Every read-only analysis; their order and bookkeeping live in
    /// `hir_analyses::run_all`.
    fn run_analyses(&mut self) {
        let prof = self.prof;
        timed(prof, "analyses", 1, || {
            analyses::run_all(
                &mut self.ctx.program,
                self.ctx.opts.optional_passes.are_enabled(),
                prof,
                &mut self.errors,
            );
        });
    }

    /// The trait-shape refusals, two of them gated.
    ///
    /// E0605 (a trait with no implementors used as a value type) and E0709 (a
    /// trait-typed field holding a class implementer) need the whole
    /// implementor surface, so they run only on a full user compilation; the
    /// editor and stdlib paths see implementors that live in another unit. Both
    /// read `trait_dispatch_rows` / `trait_box_rows`, hence after
    /// [`Self::run_analyses`].
    ///
    /// E0610 concludes from a presence, not an absence, so a partial view
    /// cannot make it wrong and it runs always.
    fn run_value_trait_check(&mut self) {
        if self.ctx.opts.entry_point.is_required() && !self.ctx.opts.is_stdlib_module {
            checks::value_trait_use::check(&self.ctx.program, &mut self.errors);
            checks::trait_field_gate::check(&self.ctx.program, &mut self.errors);
        }
        checks::trait_handle_dispatch::check(&self.ctx.program, &mut self.errors);
    }

    /// Debug-only post-conditions: well-formedness, every analysis ran,
    /// references valid.
    fn assert_invariants(&self) {
        #[cfg(debug_assertions)]
        {
            self.ctx.program.assert_well_formed();
            self.ctx.program.assert_bodies_hold_no_placeholder();
            self.ctx.program.assert_analyses_ran();
            self.ctx.program.validate_references();
        }
    }
}
