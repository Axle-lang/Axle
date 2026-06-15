//! Cross-crate export index — what each crate of a workspace build makes
//! visible to its dependents.
//!
//! Filled crate-by-crate by the workspace pipeline (`record_exports`)
//! right after a crate's names are registered, then read by the
//! cross-crate resolvers (`use <dep>::Item` in `preregister_ids`, the
//! qualified `dep::item(..)` call in `free_function`). Lives on
//! [`super::LowerCtx`]. Empty and unconsulted on the single-crate path.

use std::collections::{HashMap, HashSet};

use axle_hir::{CrateId, FunctionId, TypeId};

/// A crate's exported (and privately-declared) top-level items, indexed
/// by bare name. `functions` / `types` hold the `pub` items visible to
/// dependents; `private_*` record the non-`pub` names so cross-crate
/// resolution can tell "no such item" (E0027) from "item is not `pub`"
/// (E0028).
#[derive(Default)]
pub(crate) struct CrateExports {
    pub functions: HashMap<String, FunctionId>,
    pub types: HashMap<String, TypeId>,
    pub private_functions: HashSet<String>,
    pub private_types: HashSet<String>,
}

/// The outcome of resolving a `dep::item` reference against a crate's
/// exports — used by the cross-crate call / type resolvers to pick the
/// right diagnostic.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CrateItem {
    Function(FunctionId),
    Type(TypeId),
    /// The name exists in the crate but is not `pub` (→ E0028).
    Private,
    /// No top-level item of that name in the crate (→ E0027).
    Missing,
}

/// Per-crate export index for a workspace build. Empty (and unconsulted)
/// on the single-crate path.
#[derive(Default)]
pub(crate) struct ExportTable {
    by_crate: HashMap<CrateId, CrateExports>,
}

impl ExportTable {
    /// Record one crate's export index, replacing any prior entry.
    pub(crate) fn set(&mut self, crate_id: CrateId, exports: CrateExports) {
        self.by_crate.insert(crate_id, exports);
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
        } else if exports.private_functions.contains(item) || exports.private_types.contains(item) {
            CrateItem::Private
        } else {
            CrateItem::Missing
        }
    }
}
