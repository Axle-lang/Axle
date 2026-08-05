//! The pipeline's front half — per-crate synthesis, name registration,
//! export recording, body lowering, and crate-symbol mangling.
//!
//! Split off [`super::orchestrate`] along the phase boundary: everything
//! here runs *before* the transform / check / analysis schedules, walks
//! the AST crate-by-crate, and owns the multi-crate base/local view
//! discipline. The late phases (schedules, async lowering, invariants)
//! stay in `orchestrate`.

use super::orchestrate::SemaPipeline;
use super::support::type_decl_name;
use crate::hir_builder::exports::CrateExports;
use crate::hir_builder::{passes, synthesis};
use axle_ast::{DeclarationKind, Program, Visibility};
use axle_hir::CrateId;

impl SemaPipeline<'_> {
    /// Synthesis + name registration + body lowering for every crate,
    /// dependency-first. The stdlib prelude is synthesised once into the
    /// shared `base` view; each crate's user names live in a fresh
    /// `local` view that is discarded before the next crate, so two
    /// crates' identically-named items never collide. A single-crate
    /// build runs the loop once with everything in `local` — byte-for-byte
    /// the legacy path.
    pub(super) fn lower_all_crates(&mut self) {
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
                DeclarationKind::Variable(v) => {
                    // `CrateExports` holds only functions and types, so a
                    // `pub` top-level global (a `const` / type-first variable)
                    // has no cross-crate export slot. Record its name instead of
                    // flagging the declaration: an intra-crate `pub const` — the
                    // overwhelmingly common case, and this table is unconsulted
                    // on the single-crate path — is perfectly legal and must not
                    // error; only an *actual* `use dep::<name>` resolving to this
                    // global surfaces E0035 (at the import site, in `xcrate`).
                    if public {
                        exports.globals.insert(v.name.clone());
                    } else {
                        exports.private_globals.insert(v.name.clone());
                    }
                }
                DeclarationKind::Use(_) => {
                    // A `use` re-export is not an item this crate owns; there
                    // is nothing to snapshot into its export table.
                }
            }
        }
        self.ctx.exports.set(id, exports);
    }

    /// Stamp a crate-mangled `link_name` on every dependency-crate
    /// function so two crates' identically-named items get distinct LLVM
    /// symbols. Only dependency crates are mangled: the entry bin
    /// (`root_bin`, including `main`) keeps its symbols, and a
    /// function that is native or already carries an `@link_name` (every
    /// stdlib binding) is left untouched. Runs after `synthesize_destructors`
    /// (so a synthesised dtor of a dependency-crate class — which carries
    /// that crate's `crate_id` — gets mangled like every other dependency
    /// symbol), writing only `program.functions`.
    pub(super) fn stamp_crate_symbols(&mut self) {
        for f in &mut self.ctx.program.functions {
            if f.crate_id == self.root_bin || f.is_native || f.link_name.is_some() {
                continue;
            }
            if let Some(name) = self.crate_names.get(&f.crate_id) {
                f.link_name = Some(axle_common::abi::crate_symbol::mangle(name, &f.name));
            }
        }
    }
}
