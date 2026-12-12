//! The abstract instances a generic stdlib class names, as metadata entries.
//!
//! `ArrayListIterator<T>` written inside `ArrayList<T>` is an abstract instance
//! in the stdlib build: no stdlib class carries its name, so a user compilation
//! could not resolve what the carried bodies say about it. [`abstract_instances_of`]
//! lists them, dependencies first, with what synthesis needs to mint each again.

use std::collections::BTreeSet;

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::{HirField, HirProgram, HirTypeDef};
use axle_hir_exports::AbstractInstanceExport;

use super::generic_body_refs::{collect_generic_body_refs, collect_user_ids};
use super::metadata::{hir_type_to_ref_with_hir, method_slot_names, type_name_of};

/// The abstract instances named by a generic class's fields, signatures and
/// bodies, closed over their own arguments.
///
/// Ascending by id, which is dependency order: an instance's arguments are
/// minted before it.
pub(crate) fn abstract_instances_of(
    hir: &HirProgram,
    fields: &[HirField],
    methods: &[FunctionId],
) -> Vec<AbstractInstanceExport> {
    named_ids(hir, fields, methods)
        .into_iter()
        .filter_map(|raw| export_of(hir, TypeId::new(raw)))
        .collect()
}

/// Every abstract instance reachable from the class, by raw id.
fn named_ids(hir: &HirProgram, fields: &[HirField], methods: &[FunctionId]) -> BTreeSet<u32> {
    let mut pending: Vec<TypeId> = Vec::new();
    for field in fields {
        collect_user_ids(&field.ty, &mut |id| pending.push(id));
    }
    let bodies = methods
        .iter()
        .filter_map(|fid| hir.functions.get(fid.0 as usize))
        .filter(|f| !f.is_native);
    for method in bodies {
        let refs = collect_generic_body_refs(hir, method);
        pending.extend(refs.types.iter().map(|(raw, _)| TypeId::new(*raw)));
    }
    let mut found = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !hir.class_is_abstract_instance(id) || !found.insert(id.0) {
            continue;
        }
        if let Some((_, HirTypeDef::Class { type_args, .. })) = hir.types.get(id.0 as usize) {
            for arg in type_args {
                collect_user_ids(arg, &mut |dependency| pending.push(dependency));
            }
        }
    }
    found
}

/// The entry for one abstract instance, or `None` when it is not a class cut
/// from a named template.
fn export_of(hir: &HirProgram, id: TypeId) -> Option<AbstractInstanceExport> {
    match hir.types.get(id.0 as usize) {
        Some((
            _,
            HirTypeDef::Class {
                name,
                template_id: Some(template),
                type_args,
                methods,
                ..
            },
        )) => Some(AbstractInstanceExport {
            name: name.clone(),
            template: type_name_of(hir, *template)?,
            args: type_args
                .iter()
                .map(|arg| hir_type_to_ref_with_hir(hir, arg))
                .collect(),
            method_slots: method_slot_names(hir, methods),
        }),
        _ => None,
    }
}
