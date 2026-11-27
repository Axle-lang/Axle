//! Export recording and crate-symbol mangling — the multi-crate bookkeeping of
//! [`SemaPipeline`], kept apart from per-crate lowering in [`super::front`].
//!
//! Entry: a crate's names are registered (`record_exports`), or the program is
//! clean and frozen (`stamp_crate_symbols`). Exit: the workspace export table
//! knows the crate's public items; every dependency-crate function carries a
//! crate-qualified symbol.

use std::collections::HashMap;

use axle_ast::declaration::{FunctionDecl, UseDecl, VariableDecl};
use axle_ast::{Declaration, DeclarationKind, Program};
use axle_common::abi::crate_symbol;
use axle_hir::{naming, CrateId};

use super::orchestrate::SemaPipeline;
use super::support::type_decl_name;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::exports::{CrateExports, ExportedStatic};
use crate::hir_builder::{declaration_visitor, passes, type_def};

impl SemaPipeline<'_> {
    /// Snapshot one crate's `pub` (and private) top-level items into the
    /// workspace export table, so a dependent crate's `use <alias>::Item`
    /// can resolve against it. Reads the just-registered `local` IdTable;
    /// `Declaration.visibility` decides public vs private. Runs after
    /// `register_names`, before `lower_bodies` and the view is cleared.
    pub(super) fn record_exports(&mut self, ast: &Program, id: CrateId) {
        let mut exports = CrateExports::default();
        // Every `pub static` a class of this crate publishes, keyed by the
        // class's **declared** name. Kept beside `exports` because the export
        // entry is keyed by the name a dependent writes and this one by the
        // name this crate declares: a `pub use` that renames re-keys from here.
        let mut statics_by_class: HashMap<String, Vec<ExportedStatic>> = HashMap::new();
        // The re-exports, recorded after the declarations: a `pub use` of a
        // class declared below it still finds what this walk keyed.
        let mut reexports: Vec<&UseDecl> = Vec::new();

        for decl in declaration_visitor::non_synthetic_declarations(ast) {
            let public = decl.visibility.is_exported();
            match &decl.kind {
                DeclarationKind::Function(f) => self.export_function(&mut exports, f, public),
                DeclarationKind::Struct(_)
                | DeclarationKind::Class(_)
                | DeclarationKind::Exception(_)
                | DeclarationKind::Trait(_)
                | DeclarationKind::Enum(_)
                | DeclarationKind::TypeAlias(_) => {
                    self.export_type(&mut exports, &mut statics_by_class, decl, public);
                }
                DeclarationKind::Variable(v) => self.export_global(&mut exports, v, public),
                // A block gives a trait of this crate to a type; the trait is
                // what a dependent names, and it is exported on its own.
                DeclarationKind::Impl(_) => {}
                // A re-export is deferred to the loop below so it reads a
                // complete export table. A bare `use` scopes a name here
                // without saying what the crate hands on, the distinction `pub`
                // draws.
                DeclarationKind::Use(u) => {
                    if public {
                        reexports.push(u);
                    }
                }
            }
        }

        for u in reexports {
            record_reexports(&mut exports, &self.ctx, &statics_by_class, u);
        }
        self.ctx.crate_ctx.exports.set(id, exports);
    }

    fn export_function(&self, exports: &mut CrateExports, f: &FunctionDecl, public: bool) {
        let Some(fid) = self.ctx.naming.ids.lookup_function(&f.name) else {
            return;
        };
        if public {
            exports.functions.insert(f.name.clone(), fid);
        } else {
            exports.private_functions.insert(f.name.clone());
        }
    }

    fn export_type(
        &mut self,
        exports: &mut CrateExports,
        statics_by_class: &mut HashMap<String, Vec<ExportedStatic>>,
        decl: &Declaration,
        public: bool,
    ) {
        let Some(name) = type_decl_name(&decl.kind) else {
            return;
        };
        let statics = self.public_class_statics(decl);
        if !statics.is_empty() {
            statics_by_class.insert(name.to_string(), statics);
        }
        let Some(tid) = self.ctx.naming.ids.lookup_type(name) else {
            return;
        };
        // The default bodies of a trait live on its AST, which a dependent
        // crate's lowering no longer holds.
        if let DeclarationKind::Trait(t) = &decl.kind {
            type_def::record_trait_source(&mut self.ctx, t, tid);
        }
        if !public {
            exports.private_types.insert(name.to_string());
            return;
        }
        exports.types.insert(name.to_string(), tid);
        // A `pub static` field is a global no `use` names (a dependent writes
        // `Flags::RESIZABLE`), so it rides with its class or is published to
        // no one.
        if let Some(statics) = statics_by_class.get(name) {
            exports.statics.insert(name.to_string(), statics.clone());
        }
    }

    /// A workspace lowers every crate into one program, so a dependency's
    /// global already has a slot; the entry is what lets `use dep::NAME` find
    /// it. A global the id table never saw failed its own declaration, whose
    /// error is filed, and exporting a name with no slot would add a second,
    /// misleading one.
    fn export_global(&self, exports: &mut CrateExports, v: &VariableDecl, public: bool) {
        match self.ctx.naming.ids.lookup_global(&v.name) {
            Some((gid, ty)) if public => {
                exports.globals.insert(v.name.clone(), (gid, ty.clone()));
            }
            Some(_) | None => {
                exports.private_globals.insert(v.name.clone());
            }
        }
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
/// Every kind of item the export table carries is handed on: a function, a
/// type, a top-level constant's slot — and, with a type, the `pub static`
/// fields that ride with it. A re-export that dropped a kind would make the
/// name resolve for a dependent crate and the constant named through it not,
/// which reads as a name the dependency never published.
///
/// The alias is the exported name. `pub use dep::add as plus;` hands on
/// `plus`, because that is the name this crate offers — a dependent that has
/// never heard of `dep` should not have to guess the original.
fn record_reexports(
    exports: &mut CrateExports,
    ctx: &LowerCtx,
    statics_by_class: &HashMap<String, Vec<ExportedStatic>>,
    u: &UseDecl,
) {
    let ids = &ctx.naming.ids;
    // A path rooted at a dependency alias re-exports that crate's item, so its
    // statics are in that crate's export table; a path rooted anywhere else —
    // `crate::`, `std::`, a bare name — re-exports this crate's own, which
    // `statics_by_class` keys.
    let dep_root = u
        .path
        .first()
        .map(|segment| segment.name.as_str())
        .filter(|root| ctx.crate_ctx.dep_aliases.contains_key(*root));

    let mut leaves = Vec::new();
    passes::collect_use_leaves(&u.tree, &mut leaves);
    for (alias, name) in leaves {
        if let Some(fid) = ids.lookup_function(&alias) {
            exports.functions.insert(alias, fid);
            continue;
        }
        if let Some(tid) = ids.lookup_type(&alias) {
            let statics = match dep_root {
                Some(dep) => ctx.crate_class_statics(dep, &name),
                // This crate's own class, or one an earlier re-export in this
                // crate already keyed: a façade that hands a dependency's
                // class on through a module of its own reads it here.
                None => statics_by_class
                    .get(&name)
                    .or_else(|| exports.statics.get(&name))
                    .cloned()
                    .unwrap_or_default(),
            };
            if !statics.is_empty() {
                exports.statics.insert(alias.clone(), statics);
            }
            exports.types.insert(alias, tid);
            continue;
        }
        // A constant is a global slot, and the dependent binds its own name to
        // it. A leaf of no known kind — a module, or a name whose own `use`
        // already failed — exports nothing.
        if let Some((gid, ty)) = ids.lookup_global(&alias) {
            exports.globals.insert(alias, (gid, ty.clone()));
        }
    }
}
