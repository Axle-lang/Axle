//! The pipeline's front half — per-crate synthesis, name registration,
//! export recording, body lowering, and crate-symbol mangling.
//!
//! Split off [`super::orchestrate`] along the phase boundary: everything
//! here runs *before* the transform / check / analysis schedules, walks
//! the AST crate-by-crate, and owns the multi-crate base/local view
//! discipline. The late phases (schedules, async lowering, invariants)
//! stay in `orchestrate`.

use std::mem;

use axle_ast::declaration::UseDecl;
use axle_ast::{Declaration, DeclarationKind, Program};
use axle_common::abi::crate_symbol;
use axle_hir::{naming, CrateId};

use super::orchestrate::SemaPipeline;
use super::support::type_decl_name;
use crate::hir_builder::ctx::{IdTable, LowerCtx};
use crate::hir_builder::exports::{CrateExports, ExportedStatic};
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::{declaration_visitor, passes, synthesis};

impl SemaPipeline<'_> {
    /// Synthesis + name registration + body lowering for every crate,
    /// dependency-first. The stdlib prelude is synthesised once into the
    /// shared `base` view; each crate's user names live in a fresh
    /// `local` view that is discarded before the next crate, so two
    /// crates' identically-named items never collide. A single-crate
    /// build runs the loop once with everything in `local` — byte-for-byte
    /// the single-crate behaviour.
    pub(super) fn lower_all_crates(&mut self) {
        self.synthesising_stdlib(synthesis::synthesize_prelude);

        let crates = mem::take(&mut self.crates);
        for cf in &crates {
            self.ctx.enter_crate(cf.id, &cf.deps);
            // `use` / `extends`-base synthesis pulls in stdlib symbols; the
            // crate's own names come next, in `local`.
            self.synthesising_stdlib(|ctx| {
                synthesis::synthesize_imports(ctx, cf.ast);
                synthesis::synthesize_user_class_bases(ctx, cf.ast);
            });

            self.register_names(cf.ast);
            if self.multi {
                self.record_exports(cf.ast, cf.id);
            }
            self.lower_bodies(cf.ast);

            if self.multi {
                self.ctx.naming.ids.clear_crate_view();
            }
        }

        // Both run after every crate, because they read what the crates
        // declared, and before the freeze, because they mint ids.
        calls::synth_declared_boxes(&mut self.ctx);
        self.synthesising_stdlib(synthesis::close_exception_hierarchy);

        // The libraries the selected ASTs owe the link line — every crate
        // contributes, since a dependency's `extern "C" from` block is as
        // much a symbol the linker must resolve as the root's. Read off the
        // `@target`-filtered programs, so a block this build selects away
        // names nothing.
        self.ctx.program.link_libs = passes::link_libs::named_by(crates.iter().map(|cf| cf.ast));
    }

    /// Run a stdlib-synthesis step with its names routed to the shared `base`
    /// view, so one `IOException` serves every crate. A no-op wrapper on the
    /// single-crate path.
    fn synthesising_stdlib(&mut self, step: impl FnOnce(&mut LowerCtx)) {
        if self.multi {
            self.ctx.naming.ids.set_registering_base(true);
        }
        step(&mut self.ctx);
        if self.multi {
            self.ctx.naming.ids.set_registering_base(false);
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
        // Install every class's method table before any body lowers, so a
        // call reaches a method of a class declared further down the file —
        // the same availability guarantee the field layouts above give
        // inherited access.
        passes::preregister_method_tables(&mut self.ctx, ast);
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
        for decl in declaration_visitor::non_synthetic_declarations(ast) {
            let public = decl.visibility.is_exported();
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
                | DeclarationKind::Exception(_)
                | DeclarationKind::Trait(_)
                | DeclarationKind::Enum(_)
                | DeclarationKind::TypeAlias(_) => {
                    if let Some(name) = type_decl_name(&decl.kind) {
                        if let Some(tid) = self.ctx.naming.ids.lookup_type(name) {
                            if public {
                                exports.types.insert(name.to_string(), tid);
                                // A `pub static` field is a global named
                                // `Class::FIELD`, and no `use` ever names it:
                                // a dependent imports the class and writes
                                // `Flags::RESIZABLE`. It rides with the class,
                                // or a published constant is one only inside
                                // the crate that declares it.
                                let statics = self.public_class_statics(decl);
                                if !statics.is_empty() {
                                    exports.statics.insert(name.to_string(), statics);
                                }
                            } else {
                                exports.private_types.insert(name.to_string());
                            }
                        }
                    }
                }
                DeclarationKind::Variable(v) => {
                    // A workspace lowers every crate into one program, so a
                    // dependency's global already has a slot a dependent
                    // could read; the export entry is what lets `use dep::NAME`
                    // find it, carrying the id and type an import binds the
                    // local name to.
                    match self.ctx.naming.ids.lookup_global(&v.name) {
                        Some((gid, ty)) => {
                            let entry = (gid, ty.clone());
                            if public {
                                exports.globals.insert(v.name.clone(), entry);
                            } else {
                                exports.private_globals.insert(v.name.clone());
                            }
                        }
                        // A global the id table never saw is one whose own
                        // declaration failed; the error for that is already
                        // filed, and exporting a name with no slot would
                        // turn it into a second, misleading one.
                        None => {
                            exports.private_globals.insert(v.name.clone());
                        }
                    }
                }
                DeclarationKind::Use(u) => {
                    // `pub use dep::item;` — a re-export. `CrateExports` is
                    // keyed by name and holds an id, not a declaration site,
                    // so a foreign `FunctionId` sits in it like a local one.
                    // A bare `use` is left alone: it scopes a name here
                    // without saying what the crate hands on — the distinction
                    // `pub` draws.
                    if public {
                        record_reexports(&mut exports, &self.ctx.naming.ids, u);
                    }
                }
            }
        }
        self.ctx.crate_ctx.exports.set(id, exports);
    }

    /// Stamp a crate-mangled `link_symbol` on every dependency-crate
    /// function so two crates' identically-named items get distinct LLVM
    /// symbols. Only dependency crates are mangled: the entry bin
    /// (`root_bin`, including `main`) keeps its symbols, and a
    /// function that is native or already carries an `@link(symbol = …)` (every
    /// stdlib binding) is left untouched. Runs after `synthesize_destructors`
    /// (so a synthesised dtor of a dependency-crate class — which carries
    /// that crate's `crate_id` — gets mangled like every other dependency
    /// symbol), writing only `program.functions`.
    pub(super) fn stamp_crate_symbols(&mut self) {
        for f in &mut self.ctx.program.functions {
            if f.crate_id == self.root_bin || f.is_native || f.link_symbol.is_some() {
                continue;
            }
            if let Some(name) = self.crate_names.get(&f.crate_id) {
                f.link_symbol = Some(crate_symbol::mangle(name, &f.name));
            }
        }
    }
    /// The `pub static` fields a class-carrying declaration publishes — a
    /// `class` and an `exception` alike, since both spell a class body and
    /// both reach `class_statics::register` — each with the global slot that
    /// registry gave it.
    ///
    /// A field the id table never saw is skipped rather than exported with no
    /// slot: its own declaration already failed, and publishing the name would
    /// turn one error into two.
    fn public_class_statics(&self, decl: &Declaration) -> Vec<ExportedStatic> {
        let Some(body) = decl.class_body() else {
            return Vec::new();
        };
        body.public_static_fields()
            .filter_map(|f| {
                let key = naming::static_field_of(body.name, &f.name);
                let (id, ty) = self.ctx.naming.ids.lookup_global(&key)?;
                Some(ExportedStatic {
                    field: f.name.clone(),
                    id,
                    ty: ty.clone(),
                })
            })
            .collect()
    }
}

/// Snapshot the leaves of a `pub use` into `exports`, so a dependent crate
/// resolving one of those names reaches whatever this crate's own `use`
/// already bound it to.
///
/// The lookup is on the local IdTable and it is already populated:
/// `register_names` — which runs `preregister_ids::on_use` — completes before
/// `record_exports`, so a leaf that resolved at all resolves here too. One
/// that did not resolve was reported at its own `use` line, and re-exporting
/// nothing is the correct answer for it.
///
/// The alias is the exported name. `pub use dep::add as plus;` hands on
/// `plus`, because that is the name this crate offers — a dependent that has
/// never heard of `dep` should not have to guess the original.
fn record_reexports(exports: &mut CrateExports, ids: &IdTable, u: &UseDecl) {
    let mut leaves = Vec::new();
    passes::collect_use_leaves(&u.tree, &mut leaves);
    for (alias, _name) in leaves {
        if let Some(fid) = ids.lookup_function(&alias) {
            exports.functions.insert(alias.clone(), fid);
            continue;
        }
        if let Some(tid) = ids.lookup_type(&alias) {
            exports.types.insert(alias, tid);
        }
    }
}
