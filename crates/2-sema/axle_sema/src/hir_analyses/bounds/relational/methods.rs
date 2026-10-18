//! The program-wide method-resolution table — a `(class, method slot) -> FunctionId`
//! map every phase that resolves a `Method` call reads.
//!
//! Built once from the program's class definitions before the phases run, so a
//! call site resolves without borrowing the whole program (the elision loop holds
//! `program` mutably). The CFG builder, the container tiers, the interprocedural
//! tiers, the fault elision and the class-invariant fixpoint all read it.
//!
//! Entry: a program. Exit: a [`MethodTable`] resolved from that program alone,
//! borrowing nothing back, so the caller may mutate the program it was built from.

use std::collections::HashMap;

use axle_hir::{FunctionId, HirCallExpr, HirCallTarget, HirProgram, HirTypeDef, MethodId, TypeId};

/// A `(class, method-slot) -> FunctionId` resolution table.
///
/// Indexes **classes only**, so [`Self::callee`] answers `None` for a
/// `HirCallTarget::Method` whose class is a struct, enum or exception rather
/// than a class. That is the known limit of this table, and it is the door
/// *every* `Method` call goes through — the single-class consumer
/// (`grow_precondition::is_target`) and the program-wide ones alike
/// (`size_ctx::call_record`, `sealed_callees::callees_of_unrecorded_bodies`).
/// Only `positivity_discharge::resolve_method_fid` reads the wider
/// [`HirProgram::resolve_method`], which indexes classes, exceptions, structs
/// and enums, because its whole-program walk treats a method-bearing definition
/// it cannot answer as a call site it never sees. A consumer that must not miss
/// a `Method` site reads `resolve_method`; one that reads this table accepts the
/// class-only coverage.
#[derive(Debug, Default)]
pub(crate) struct MethodTable {
    slots: HashMap<(TypeId, MethodId), FunctionId>,
}

impl MethodTable {
    /// The table of every class's method list.
    pub(crate) fn build(program: &HirProgram) -> Self {
        let mut slots = HashMap::new();
        for (id, def) in &program.types {
            if let HirTypeDef::Class { methods, .. } = def {
                for (slot, &fid) in methods.iter().enumerate() {
                    slots.insert((*id, MethodId::new(slot as u32)), fid);
                }
            }
        }
        Self { slots }
    }

    /// The function bound to `class`'s method slot, if the class is indexed.
    pub(crate) fn method(&self, class: TypeId, method: MethodId) -> Option<FunctionId> {
        self.slots.get(&(class, method)).copied()
    }

    /// The function a direct call lands on: a `Function` target, or a `Method`
    /// of an indexed class. `None` for every other target, which has no single
    /// positional body to name.
    pub(crate) fn callee(&self, call: &HirCallExpr) -> Option<FunctionId> {
        match &call.target {
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method { class, method } => self.method(*class, *method),
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }
}
