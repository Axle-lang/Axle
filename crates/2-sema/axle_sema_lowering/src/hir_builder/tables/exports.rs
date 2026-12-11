//! Cross-crate export index — what each crate of a workspace build makes
//! visible to its dependents.
//!
//! Filled crate-by-crate by the workspace pipeline (`record_exports`)
//! right after a crate's names are registered, then read by the
//! cross-crate resolvers (`use <dep>::Item` in `preregister_ids`, the
//! qualified `dep::item(..)` call in `free_function`). Lives on
//! [`LowerCtx`](crate::hir_builder::ctx::LowerCtx). Empty and unconsulted on the
//! single-crate path.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axle_hir_core::ids::{CrateId, FunctionId, GlobalId, TypeId};
use axle_hir_core::ty::HirType;

use axle_ast::declaration::TraitDecl;

/// A trait declaration kept whole, so a crate that depends on the declaring one
/// can graft the trait's default method bodies onto its own implementers.
///
/// The default *body* lives only on the AST (`HirTypeDef::Trait` carries the
/// contract), and a dependency's AST is gone once its crate has been lowered;
/// this is the copy that outlives it.
#[derive(Clone)]
pub(crate) struct TraitSource {
    /// Shared, not copied per reader: every implementer of the trait reads it.
    pub decl: Arc<TraitDecl>,
    /// The trait's supertraits, resolved in the **declaring** crate's namespace.
    /// A name written there may mean nothing in a dependent crate, so the
    /// closure is walked by id.
    pub supertraits: Vec<TypeId>,
}

/// One `pub static` field a `pub` class publishes.
///
/// A named group rather than a triple, because it travels: the export walk
/// builds it, the table holds it, and the import binds it. Three positional
/// values of which two are a name and a type invite the inversion a name
/// prevents.
#[derive(Clone)]
pub(crate) struct ExportedStatic {
    /// The field's own name — `RESIZABLE`, not `Flags::RESIZABLE`.
    pub field: String,
    /// The global slot `class_statics::register` gave it.
    pub id: GlobalId,
    pub ty: HirType,
}

/// A crate's exported (and privately-declared) top-level items, indexed
/// by bare name. `functions` / `types` hold the `pub` items visible to
/// dependents; `private_*` record the non-`pub` names so cross-crate
/// resolution can tell "no such item" (E0036) from "item is not `pub`"
/// (E0028).
#[derive(Default)]
pub(crate) struct CrateExports {
    pub functions: HashMap<String, FunctionId>,
    pub types: HashMap<String, TypeId>,
    pub private_functions: HashSet<String>,
    pub private_types: HashSet<String>,
    /// `pub` top-level globals (a `const` / type-first variable), with the
    /// slot and type a dependent binds the name to.
    ///
    /// A workspace lowers every crate into one `HirProgram`, so a
    /// dependency's global already *exists* where a dependent could read
    /// it; what was missing was the export entry that lets a `use
    /// dep::NAME` find it. Carrying the id rather than the name is the
    /// whole difference between "a library may publish a constant" and
    /// "a library must wrap every constant in a class of static
    /// accessors", which is what every Axle library did until now.
    pub globals: HashMap<String, (GlobalId, HirType)>,
    /// A `pub` class's `pub static` fields, keyed by the **class** name.
    ///
    /// A static field is registered as a global named `Class::FIELD`, but a
    /// dependent never writes `use dep::Flags::RESIZABLE` — it imports the
    /// class and then writes `Flags::RESIZABLE`. So the entry travels with the
    /// class: importing the type brings its statics into the dependent's global
    /// table under the **local** alias, which is what makes `Alias::FIELD`
    /// resolve as well as `Flags::FIELD`.
    ///
    /// Without it the whole point of a `static` field — that a published
    /// constant needs no `WINDOW_` prefix — held only inside the declaring
    /// crate, and a library had to publish a top-level `const` beside every
    /// one of them.
    pub statics: HashMap<String, Vec<ExportedStatic>>,
    /// Non-`pub` top-level globals — resolved as `Private` (E0028), like a
    /// non-`pub` fn / type.
    pub private_globals: HashSet<String>,
}

/// The outcome of resolving a `dep::item` reference against a crate's
/// exports — used by the cross-crate call / type resolvers to pick the
/// right diagnostic.
#[derive(Debug, Clone)]
pub(crate) enum CrateItem {
    Function(FunctionId),
    Type(TypeId),
    /// A `pub` top-level global: the slot to bind, and its type.
    Global(GlobalId, HirType),
    /// The name exists in the crate but is not `pub` (→ E0028).
    Private,
    /// No top-level item of that name in the crate (→ E0036).
    Missing,
}

/// Per-crate export index for a workspace build. Empty (and unconsulted)
/// on the single-crate path.
#[derive(Default)]
pub(crate) struct ExportTable {
    by_crate: HashMap<CrateId, CrateExports>,
    /// Every trait of the workspace by its id. Ids are unique across the merged
    /// program, so an alias, a re-export and the declared name all reach the
    /// same entry.
    trait_sources: HashMap<TypeId, TraitSource>,
}

impl ExportTable {
    /// Keep trait `id`'s declaration for the crates that depend on its crate.
    pub(crate) fn record_trait_source(&mut self, id: TypeId, source: TraitSource) {
        self.trait_sources.insert(id, source);
    }

    /// The declaration of trait `id`, when it was declared by a workspace crate.
    pub(crate) fn trait_source(&self, id: TypeId) -> Option<&TraitSource> {
        self.trait_sources.get(&id)
    }

    /// Record one crate's export index, replacing any prior entry.
    pub(crate) fn set(&mut self, crate_id: CrateId, exports: CrateExports) {
        self.by_crate.insert(crate_id, exports);
    }

    /// The `pub static` fields crate `dep`'s class `class` publishes.
    ///
    /// Separate from [`Self::resolve`] because it answers about a name that is
    /// *not* the imported item: the dependent imports the class, and these
    /// come along with it.
    pub(crate) fn class_statics(&self, dep: CrateId, class: &str) -> Vec<ExportedStatic> {
        self.by_crate
            .get(&dep)
            .and_then(|e| e.statics.get(class))
            .cloned()
            .unwrap_or_default()
    }

    /// Resolve a bare `item` name against crate `dep`'s exports.
    /// Functions win over types on a name clash (a crate can't declare a
    /// fn and a type with the same bare name, so this is unambiguous in
    /// practice).
    pub(crate) fn resolve(&self, dep: CrateId, item: &str) -> CrateItem {
        let Some(exports) = self.by_crate.get(&dep) else {
            return CrateItem::Missing;
        };
        if let Some(&fid) = exports.functions.get(item) {
            CrateItem::Function(fid)
        } else if let Some(&tid) = exports.types.get(item) {
            CrateItem::Type(tid)
        } else if let Some((gid, ty)) = exports.globals.get(item) {
            CrateItem::Global(*gid, ty.clone())
        } else if exports.private_functions.contains(item)
            || exports.private_types.contains(item)
            || exports.private_globals.contains(item)
        {
            CrateItem::Private
        } else {
            CrateItem::Missing
        }
    }
}
