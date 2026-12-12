//! [`CrateCtx`] — the crate being lowered and the tables its cross-crate
//! resolution reads.
//!
//! Pipeline role: a workspace build installs one crate's context before walking
//! that member's declarations, and the cross-crate resolvers then answer
//! `dep::item` against the tables it installed. A single-crate build enters the
//! root crate with no dependencies and records no exports, so the context is
//! inert by the emptiness of both tables rather than by skipping the step.
//!
//! Entry invariant: the two halves of that state are installed by the two
//! steps of one loop iteration — [`LowerCtx::enter_crate`] writes the crate and
//! its aliases, `record_exports` fills the export table beside them. An alias
//! the export table does not back resolves every `dep::item` through it to
//! `Missing`, and an export entry no alias can name is unreachable.
//!
//! Exit invariant: the tables describe the crate entered last. The module whose
//! declarations are being lowered is per-declaration state and stays on
//! [`LowerCtx`]: a trait's default body and a `when` method are grafted onto a
//! class in another file, so the module moves per declaration while the crate
//! does not.

use std::collections::HashMap;

use axle_hir_core::ids::{CrateId, TypeId};

use super::lower_ctx::LowerCtx;
use crate::hir_builder::exports::{CrateItem, ExportTable, ExportedStatic, TraitSource};

/// The per-crate state of one lowering run: which crate is being lowered, the
/// `use <alias>::…` names it maps to a dependency's [`CrateId`], and the
/// whole-workspace index of what each dependency makes visible.
#[derive(Default)]
pub(crate) struct CrateCtx {
    /// The crate whose declarations are currently being lowered. Stamped
    /// onto every `HirFunction` built in this pass so the symbol-mangling
    /// step can give two crates' identically-named items distinct LLVM
    /// symbols. [`CrateId::ROOT`] on the single-crate path.
    pub current_crate: CrateId,

    /// The current crate's dependency aliases — the `use <alias>::…`
    /// names mapped to the dependency's [`CrateId`]. Consulted when a
    /// path's root segment is neither a local name nor a stdlib module
    /// alias. Empty on the single-crate path.
    pub dep_aliases: HashMap<String, CrateId>,

    /// Per-crate export index of the whole workspace — what each
    /// dependency makes visible (its `pub` items). Filled crate-by-crate
    /// before lowering; read by cross-crate resolution. Empty on the
    /// single-crate path.
    pub exports: ExportTable,
}

impl LowerCtx {
    /// Begin lowering a workspace crate: stamp its [`CrateId`] (carried
    /// onto every function built until the next call), install its
    /// dependency-alias map, and clear the module left by the previous
    /// crate. The single-crate path never calls this, so the context stays
    /// at [`CrateId::ROOT`] with no dep aliases.
    pub(crate) fn enter_crate(&mut self, id: CrateId, deps: &[(String, CrateId)]) {
        self.crate_ctx.current_crate = id;
        self.crate_ctx.dep_aliases = deps.iter().cloned().collect();
        // The prelude and import synthesis run outside the declaration
        // walk, so a value left over from the previous crate would follow
        // them here.
        self.current_module = Default::default();
    }

    /// Resolve a bare `item` name exported by the dependency aliased
    /// `alias` in the current crate. Returns `None` when `alias` is not a
    /// declared dependency of this crate; otherwise the export-table
    /// outcome (function / type / private / missing).
    pub(crate) fn resolve_crate_item(&self, alias: &str, item: &str) -> Option<CrateItem> {
        let dep = *self.crate_ctx.dep_aliases.get(alias)?;
        Some(self.crate_ctx.exports.resolve(dep, item))
    }

    /// The declaration of trait `id` when a workspace crate declares it — the
    /// source a default method body is grafted from.
    pub(crate) fn trait_source(&self, id: TypeId) -> Option<&TraitSource> {
        self.crate_ctx.exports.trait_source(id)
    }

    /// The `pub static` fields a dependency's class publishes, for a `use`
    /// that imports the class. Empty for anything that is not one.
    pub(crate) fn crate_class_statics(&self, alias: &str, class: &str) -> Vec<ExportedStatic> {
        let Some(dep) = self.crate_ctx.dep_aliases.get(alias) else {
            return Vec::new();
        };
        self.crate_ctx.exports.class_statics(*dep, class)
    }
}
