//! Call-target → `FunctionId` resolution — the one canonical positional
//! resolver, kept in its own file so the `impl HirProgram` query surface
//! in `queries.rs` stays within the file-length cap.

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
    /// `hir_shared::OwnershipFacts` keeps a standalone snapshot of the same
    /// logic (it outlives a mutable borrow of the program). A `Constructor`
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
            | HirCallTarget::Lambda(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// Resolve a class's constructor to its [`FunctionId`] by name
    /// ([`crate::naming::ctor_of`]) — a linear scan over `functions`, since a
    /// `Constructor` target carries no positional method slot the canonical
    /// [`Self::resolve_call_fid`] indexes. `None` for a non-class type or an
    /// unregistered ctor.
    ///
    /// O(F) per call — right for a per-site resolution (a diagnostic); a
    /// consumer resolving *every* class's ctor builds a batch
    /// `name → FunctionId` index once instead (see `hir_analyses::may_throw`).
    pub fn resolve_ctor_fid(&self, class: TypeId) -> Option<FunctionId> {
        let HirTypeDef::Class { name, .. } = self.type_def(class) else {
            return None;
        };
        let qualified = crate::naming::ctor_of(name);
        self.functions
            .iter()
            .find(|f| f.name == qualified)
            .map(|f| f.id)
    }
}
