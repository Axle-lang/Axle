//! What a type brings with it once a reached body names it.
//!
//! Codegen calls into a type without a call being written in the HIR: the
//! destructor a release runs, the arms of a trait's dispatch `switch`, the
//! shims of a value boxed behind a trait. Each of those is keyed by a type, so
//! a type that is named keeps them all. Built once for the program.
//!
//! Every rule over-approximates on purpose:
//!
//! - a named type keeps its destructors, and names the types of its fields,
//!   its base and its subclasses, since releasing a value releases what it
//!   holds and an owner typed by a base may hold any subclass;
//! - a named **trait** keeps every body its dispatch can run — each
//!   declarer's row, the impl-block and default bodies, the box shims, the
//!   shared dispatcher and destroyer — and names every declarer, since a
//!   value typed by the trait may be any of them.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::query::destructors::DtorIndex;

use axle_sema_facts::call::trait_rows::TraitRows;

/// Per type, the functions and the further types it keeps alive.
#[derive(Debug, Default)]
pub(in crate::hir_passes) struct TypeEdges {
    functions: HashMap<TypeId, Vec<FunctionId>>,
    types: HashMap<TypeId, Vec<TypeId>>,
}

impl TypeEdges {
    pub(in crate::hir_passes) fn of(program: &HirProgram) -> Self {
        let mut edges = Self::default();
        edges.note_destructors(program);
        edges.note_composition(program);
        edges.note_trait_dispatch(program);
        edges
    }

    /// The functions `ty` keeps alive.
    pub(super) fn functions_of(&self, ty: TypeId) -> &[FunctionId] {
        self.functions.get(&ty).map_or(&[], Vec::as_slice)
    }

    /// The types `ty` names in turn.
    pub(in crate::hir_passes) fn types_of(&self, ty: TypeId) -> &[TypeId] {
        self.types.get(&ty).map_or(&[], Vec::as_slice)
    }

    fn keep_function(&mut self, ty: TypeId, function: FunctionId) {
        self.functions.entry(ty).or_default().push(function);
    }

    fn name_type(&mut self, ty: TypeId, named: TypeId) {
        self.types.entry(ty).or_default().push(named);
    }

    fn name_types_in(&mut self, ty: TypeId, named: &HirType) {
        named.for_each_named_type(&mut |id| self.name_type(ty, id));
    }

    /// Every registry a teardown is found through: the index a teardown statement
    /// resolves by, the function's own kind, and the teardown by run-time class.
    fn note_destructors(&mut self, program: &HirProgram) {
        let registered = DtorIndex::build(program);
        for (ty, _) in &program.types {
            if let Some(destructor) = registered.of_exactly(*ty) {
                self.keep_function(*ty, destructor);
            }
        }
        for function in &program.functions {
            if let HirFunctionKind::Destructor { class, .. } = function.kind {
                self.keep_function(class, function.id);
            }
        }
        for (class, teardown) in &program.class_teardown_fns {
            self.keep_function(*class, *teardown);
        }
    }

    /// Fields, payloads, the base, and — from the base — each subclass.
    fn note_composition(&mut self, program: &HirProgram) {
        for (ty, def) in &program.types {
            for field in def.declared_fields() {
                self.name_types_in(*ty, &field.ty);
            }
            if let HirTypeDef::Enum { variants, .. } = def {
                let payloads = variants.iter().flat_map(|variant| &variant.fields);
                for payload in payloads {
                    self.name_types_in(*ty, payload);
                }
            }
            if let Some(base) = def.base_class() {
                self.name_type(*ty, base);
                self.name_type(base, *ty);
            }
        }
    }

    fn note_trait_dispatch(&mut self, program: &HirProgram) {
        let rows = TraitRows::of(program);
        for trait_id in rows.traits() {
            let declarer_rows = rows.rows_of(trait_id).unwrap_or_default();
            for function in declarer_rows.iter().flatten() {
                self.keep_function(trait_id, *function);
            }
            for declarer in program.trait_impl_closure(trait_id) {
                self.name_type(trait_id, declarer);
            }
        }
        for method in &program.impl_methods {
            self.keep_function(method.trait_id, method.function);
            self.name_types_in(method.trait_id, &method.receiver);
        }
        for default in &program.trait_default_impls {
            // A row that could only name its trait is kept by the declarer.
            let owner = default.trait_id.unwrap_or(default.class_id);
            self.keep_function(owner, default.function);
        }
        for boxed in &program.trait_box_rows {
            self.name_type(boxed.trait_id, boxed.box_class);
            self.name_types_in(boxed.trait_id, &boxed.value_ty);
        }
        for (trait_id, destroyer) in &program.trait_destroy_fns {
            self.keep_function(*trait_id, *destroyer);
        }
        for (slot, dispatcher) in &program.trait_call_dispatchers {
            self.keep_function(slot.receiver_trait, *dispatcher);
        }
    }
}
