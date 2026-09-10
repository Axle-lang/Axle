//! Call-target → `FunctionId` resolution — the one canonical positional
//! resolver, kept in its own file so the `impl HirProgram` query surface
//! in `queries.rs` stays within the file-length cap.

use std::collections::HashMap;

use super::HirProgram;
use crate::expr::HirCallTarget;
use crate::ids::{FunctionId, TypeId};
use crate::HirTypeDef;

impl HirProgram {
    /// Resolve a call target to its top-level [`FunctionId`] by its
    /// **static positional signature**: a `Function` target directly, a
    /// `Method` via the class's positional method table
    /// ([`Self::resolve_method`]). Every other target — `Constructor`,
    /// `TraitMethod`, `Builtin`, `VectorBuiltin`, `Lambda`, `Import` — has
    /// no single positional signature this resolver indexes, so `None`.
    ///
    /// The one canonical positional call→`FunctionId` resolution. Sema's
    /// ownership / exception / closeable checks read it directly;
    /// `axle_hir_facts::ownership::retention::OwnershipFacts` keeps a standalone
    /// snapshot of the same logic (it outlives a mutable borrow of the
    /// program). A `Constructor`
    /// callee is resolved by name at the consumer that needs it, since it
    /// carries no positional method slot.
    pub fn resolve_call_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        match target {
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method { class, method } => {
                self.resolve_method(*class, *method).map(|f| f.id)
            }
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// Resolve a class's constructor to its [`FunctionId`] by name
    /// ([`crate::naming::ctor_of`]) — a linear scan over `functions`, since a
    /// `Constructor` target carries no positional method slot the canonical
    /// [`Self::resolve_call_fid`] indexes. `None` for a non-class type or an
    /// unregistered ctor.
    ///
    /// O(F) per call — right for a per-site resolution (a diagnostic). A
    /// consumer resolving *every* class's ctor takes
    /// [`Self::ctor_fid_by_class`] instead, which pays the name index once.
    pub fn resolve_ctor_fid(&self, class: TypeId) -> Option<FunctionId> {
        let (HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. }) =
            self.type_def(class)
        else {
            return None;
        };
        let qualified = crate::naming::ctor_of(name);
        self.functions
            .iter()
            .find(|f| f.name == qualified)
            .map(|f| f.id)
    }

    /// Every class's constructor, as `TypeId → FunctionId`.
    ///
    /// The batch form of [`Self::resolve_ctor_fid`]: one pass over `functions`
    /// to index by name, then one over `types`, so resolving every class costs
    /// O(F + T) rather than the O(F·T) that per-class scanning would.
    ///
    /// Batch and per-site answer the same question, so they live together —
    /// three analyses (`call_graph`, `may_throw`, `nofree`) each held a private
    /// copy of this map, and each copy was a place the ctor-naming convention
    /// could be updated in isolation. The comment above each said it mirrored
    /// the others, which documents a duplication rather than removing one.
    pub fn ctor_fid_by_class(&self) -> HashMap<TypeId, FunctionId> {
        let by_name = self.fn_id_by_name();
        self.types
            .iter()
            .filter_map(|(class, def)| match def {
                HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => by_name
                    .get(crate::naming::ctor_of(name).as_str())
                    .map(|fid| (*class, *fid)),
                HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. } => None,
            })
            .collect()
    }

    /// Every top-level function by its (qualified) name, in one pass.
    ///
    /// The index behind every "resolve these names" batch. A consumer that
    /// resolves one name calls [`Self::resolve_ctor_fid`] and pays O(F) once;
    /// a consumer resolving one per *type* must not pay it per type, and this
    /// is what turns that O(T·F) into O(T + F).
    ///
    /// Names are borrowed from the program, so the map lives no longer than
    /// the borrow — the right lifetime for it: an index built before more
    /// functions are pushed would answer for a program that no longer exists.
    pub fn fn_id_by_name(&self) -> HashMap<&str, FunctionId> {
        self.functions
            .iter()
            .map(|f| (f.name.as_str(), f.id))
            .collect()
    }

    /// Every trait in a **value type**'s (struct / enum) implements closure —
    /// each trait it lists plus everything those transitively `extends` (visit
    /// order, once each). Empty for a class (use
    /// [`Self::implemented_trait_closure`]) or other kinds. Both value-type
    /// conformance and value→trait boxing iterate this one set.
    pub fn value_type_trait_closure(&self, id: TypeId) -> Vec<TypeId> {
        let implements = match self.type_def(id) {
            HirTypeDef::Struct { implements, .. } | HirTypeDef::Enum { implements, .. } => {
                implements
            }
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => return Vec::new(),
        };
        let mut out: Vec<TypeId> = Vec::new();
        for &i in implements {
            crate::program::collect_trait_closure(self, i, &mut out);
        }
        out
    }

    /// The `FunctionId` of inherent method `method` on a **value type**
    /// (struct / enum), matched by simple name. `None` for a class (use
    /// [`Self::resolve_class_method_fid`]) or a non-method type. The single
    /// resolver value-type conformance and the box shim build share.
    pub fn resolve_value_method_fid(&self, id: TypeId, method: &str) -> Option<FunctionId> {
        let methods = match self.type_def(id) {
            HirTypeDef::Struct { methods, .. } | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => return None,
        };
        methods.iter().copied().find(|&fid| {
            let name = &self.function(fid).name;
            let simple = name
                .rsplit_once(crate::naming::LLVM_SEP)
                .map_or(name.as_str(), |(_, m)| m);
            simple == method
        })
    }
}
