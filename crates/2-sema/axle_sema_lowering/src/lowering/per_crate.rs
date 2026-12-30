//! Per-crate synthesis, name registration and body lowering — the loop of
//! [`Lowering`].
//!
//! Everything here walks the AST crate by crate and owns the multi-crate
//! base/local view discipline. Entry: the crates, dependency-first. Exit:
//! every declaration is HIR in the one program the crates share.

use std::collections::HashSet;
use std::mem;

use axle_ast::program::Program;

use super::crate_front::{type_decl_name, CrateFront};
use super::Lowering;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::mem::value_gestures;
use crate::hir_builder::stdlib_class;
use crate::hir_builder::tables::NameView;
use crate::hir_builder::{declaration_visitor, pre_passes, synthesis};

impl Lowering<'_> {
    /// Synthesis + name registration + body lowering for every crate,
    /// dependency-first.
    ///
    /// The stdlib prelude is synthesised once into the shared `base` view; each
    /// crate's user names live in a fresh `local` view that is discarded before
    /// the next crate, so two crates' identically-named items never collide.
    ///
    /// A single-crate build runs the loop once with everything in `local` —
    /// byte-for-byte the single-crate behaviour.
    pub(super) fn lower_all_crates(&mut self) {
        let crates = mem::take(&mut self.crates);

        // Before the prelude, the one pass that asks (`ctx::type_declarations`).
        self.ctx.set_declared_types(declared_type_names(&crates));
        self.synthesising_stdlib(synthesis::synthesize_prelude);

        for cf in &crates {
            self.ctx.enter_crate(cf.id, &cf.deps);

            // `use` / `extends`-base synthesis pulls in stdlib symbols; the
            // crate's own names come next, in `local`.
            self.synthesising_stdlib(|ctx| {
                synthesis::synthesize_imports(ctx, cf.ast);
                synthesis::synthesize_user_class_bases(ctx, cf.ast);
            });

            self.register_names(cf.ast);
            if self.has_crate_boundaries() {
                self.record_exports(cf.ast, cf.id);
            }
            self.lower_bodies(cf.ast);

            if self.has_crate_boundaries() {
                self.ctx.naming.ids.clear_crate_view();
            }
        }

        // Both run after every crate, because they read what the crates
        // declared, and before the freeze, because they mint ids.
        calls::synth_declared_boxes(&mut self.ctx);
        self.synthesising_stdlib(synthesis::close_exception_hierarchy);
    }

    /// Run a stdlib-synthesis step with its names routed to the shared `base`
    /// view, so one `IOException` serves every crate. A no-op wrapper on the
    /// single-crate path.
    fn synthesising_stdlib(&mut self, step: impl FnOnce(&mut LowerCtx)) {
        if self.has_crate_boundaries() {
            self.ctx.naming.ids.route_inserts_to(NameView::Base);
        }
        step(&mut self.ctx);
        if self.has_crate_boundaries() {
            self.ctx.naming.ids.route_inserts_to(NameView::Local);
        }
    }

    /// Pre-pass name registration: assign every `TypeId` / `FunctionId`
    /// without walking bodies.
    fn register_names(&mut self, ast: &Program) {
        pre_passes::preregister_ids(&mut self.ctx, ast);
        pre_passes::preregister_signatures(&mut self.ctx, ast);

        // Record every user class's flattened field layout in base-first
        // order so a subclass declared before its base still resolves
        // inherited field access during body lowering (pass 3).
        pre_passes::preregister_field_layouts(&mut self.ctx, ast);

        // Install every class's method table before any body lowers, so a
        // call reaches a method of a class declared further down the file —
        // the same availability guarantee the field layouts above give
        // inherited access.
        pre_passes::preregister_method_tables(&mut self.ctx, ast);

        // Validate the inheritance graph once every class id is
        // registered, so the extends-Exception guard (E0001) and the
        // inheritance-cycle check (E0032) see the complete base chain
        // regardless of source declaration order.
        pre_passes::check_inheritance(&mut self.ctx, ast);

        // Install every class's supertypes before any body lowers, so a
        // coercion to a trait or a base reads a complete subtype relation
        // whatever order the declarations come in.
        pre_passes::preregister_inheritance(&mut self.ctx, ast);

        // Write every enum's definition before any body lowers, so a body
        // builds and matches a variant whatever order the declarations come in.
        pre_passes::define_enums(&mut self.ctx, ast);
    }

    /// Conversion pass: lower each declaration body to HIR (may
    /// register nested-function names discovered in bodies).
    fn lower_bodies(&mut self, ast: &Program) {
        pre_passes::lower_declarations(&mut self.ctx, ast);
        // Every struct of this crate now has its fields, which a copy's body
        // is written from, and which an owned collection element is judged by.
        value_gestures::settle(&mut self.ctx);
        stdlib_class::settle_awaited_elements(&mut self.ctx);
    }
}

/// Every type name the crates declare at top level — the names the prelude
/// must leave to them.
///
/// One set over the whole program rather than one per crate: the prelude is
/// materialised once, ahead of every crate, and a name it provides is
/// provided to all of them.
fn declared_type_names(crates: &[CrateFront<'_>]) -> HashSet<String> {
    crates
        .iter()
        .flat_map(|cf| declaration_visitor::non_synthetic_declarations(cf.ast))
        .filter_map(|decl| type_decl_name(&decl.kind).map(str::to_string))
        .collect()
}
