//! Call-target → `FunctionId` resolution — the one canonical positional
//! resolver, kept in its own file so the `impl HirProgram` query surface
//! in `queries.rs` stays within the file-length cap.

use std::collections::HashMap;

use axle_common::OwnershipKind;

use crate::expr::{HirCallExpr, HirCallTarget, HirExpr};
use crate::ids::{FunctionId, TypeId};
use crate::program::HirProgram;
use crate::{naming, program, HirTypeDef};

/// The receiver a call's callee declares.
#[derive(Debug, Clone, Copy)]
pub struct CalleeReceiver<'a> {
    /// The callee's method name, as a diagnostic names it.
    pub method: &'a str,
    /// How the callee takes its receiver: `Mutable` and `Owned` both let it
    /// write the object.
    pub ownership: OwnershipKind,
}

impl CalleeReceiver<'_> {
    /// Whether the callee may write the receiver it is handed.
    pub fn may_write(&self) -> bool {
        matches!(
            self.ownership,
            OwnershipKind::Mutable | OwnershipKind::Owned
        )
    }
}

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
        target.named_function(|class, method| self.resolve_method(class, method).map(|f| f.id))
    }

    /// The receiver a call's callee declares, whichever way the call names it:
    /// a body ([`Self::resolve_call_fid`]) or, for a call through a trait, the
    /// contract's own `self` parameter. `None` for a callee with no receiver
    /// (a static function, a builtin, an indirect call).
    ///
    /// The one door for "does this call let its callee write the receiver", so
    /// the checks, the slot analysis and the editor lint cannot disagree on it.
    pub fn callee_receiver(&self, target: &HirCallTarget) -> Option<CalleeReceiver<'_>> {
        if let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        {
            let HirTypeDef::Trait { methods, .. } = self.type_def(*trait_id) else {
                return None;
            };
            let contract = methods.get(*method_index as usize)?;
            let receiver = contract
                .params
                .first()
                .filter(|p| p.name == naming::SELF_PARAM_NAME)?;
            return Some(CalleeReceiver {
                method: &contract.name,
                ownership: receiver.ownership,
            });
        }
        let callee = self.function(self.resolve_call_fid(target)?);
        let receiver = callee
            .receiver_param()
            .and_then(|id| callee.params.iter().find(|p| p.id == id))?;
        Some(CalleeReceiver {
            method: &callee.name,
            ownership: receiver.ownership,
        })
    }

    /// The arguments of `call` that its callee takes as `mut`: the places it
    /// may write, receiver included. Empty for a callee that names no body or
    /// contract (a builtin, an indirect call, a constructor).
    ///
    /// The one door for "which of these arguments does the call let the callee
    /// write", beside [`Self::callee_receiver`], which asks it of the receiver
    /// alone.
    pub fn lent_arguments<'a>(&'a self, call: &'a HirCallExpr) -> Vec<&'a HirExpr> {
        call.args
            .iter()
            .zip(self.callee_params(&call.target))
            .filter(|(_, param)| param.ownership == OwnershipKind::Mutable)
            .map(|(argument, _)| argument)
            .collect()
    }

    /// The parameters a call's callee declares, receiver first: a body's, or a
    /// trait contract's for a call through the trait. Empty when the target
    /// names neither.
    pub fn callee_params(&self, target: &HirCallTarget) -> &[program::HirParameter] {
        if let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        {
            return match self.type_def(*trait_id) {
                HirTypeDef::Trait { methods, .. } => methods
                    .get(*method_index as usize)
                    .map_or(&[], |contract| &contract.params[..]),
                HirTypeDef::Struct { .. }
                | HirTypeDef::Class { .. }
                | HirTypeDef::Exception { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. } => &[],
            };
        }
        self.resolve_call_fid(target)
            .map_or(&[], |fid| &self.function(fid).params[..])
    }

    /// Every class's constructor, as `TypeId → FunctionId`.
    ///
    /// Resolves by constructor name, so a class declaring several constructors
    /// maps to the first. One pass over `functions` indexes by name and one over
    /// `types` resolves, O(F + T) rather than O(F·T). Held here once so the
    /// ctor-naming convention has a single copy for `call_graph`, `may_throw`
    /// and `nofree` alike.
    pub fn ctor_fid_by_class(&self) -> HashMap<TypeId, FunctionId> {
        let by_name = self.fn_id_by_name();
        self.types
            .iter()
            .filter_map(|(class, def)| match def {
                HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => by_name
                    .get(naming::ctor_of(name).as_str())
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
    /// The index behind every "resolve these names" batch: one pass instead of
    /// a scan per type, O(T + F) rather than O(T·F). Names are borrowed from the
    /// program, so the map cannot outlive a program that more pushes would
    /// change.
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
            program::collect_trait_closure(self, i, &mut out);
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
                .rsplit_once(naming::LLVM_SEP)
                .map_or(name.as_str(), |(_, m)| m);
            simple == method
        })
    }
}
