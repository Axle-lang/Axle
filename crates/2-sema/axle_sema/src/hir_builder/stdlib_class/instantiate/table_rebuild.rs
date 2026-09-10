//! Per-instantiation side-table reconstruction: after the methods of a
//! generic class are cloned for a concrete instance, its field layout and
//! dispatch table are rebuilt from the template's so lookups on the instance
//! `TypeId` resolve to the cloned (substituted) members rather than falling
//! back to the template — which still carries `TypeParam` in its signatures.

use std::collections::HashMap;

use axle_hir::{HirType, TypeId};

use super::subst::substitute;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::ctx::MethodEntry;

/// Clone the template's field layout into the instantiation, mapping
/// each entry type through the type-argument substitution.
pub(super) fn clone_field_layout(
    ctx: &mut LowerCtx,
    template_id: TypeId,
    instance_id: TypeId,
    resolved_args: &[HirType],
) {
    let Some(layout) = ctx.naming.sigs.field_layouts.get(&template_id).cloned() else {
        return;
    };
    let substituted_layout: Vec<_> = layout
        .into_iter()
        .map(|entry| crate::hir_builder::ctx::FieldLayoutEntry {
            name: entry.name,
            ty: substitute(&entry.ty, resolved_args),
            visibility: entry.visibility,
            declared_in: entry.declared_in,
            declared_by: entry.declared_by,
            is_readonly: entry.is_readonly,
            default: entry.default,
        })
        .collect();
    ctx.naming
        .sigs
        .field_layouts
        .insert(instance_id, substituted_layout);
}

/// Build the instantiation's dispatch table from the template's: the
/// template keys on the unmangled short method names (`"add"`, `"get"`),
/// so reuse those keys and rewrite each `MethodEntry`'s `FunctionId`
/// through `fid_map`. Re-parsing the mangled clone name would mis-split
/// `…_ArrayList_i32_add` into the key `"i32_add"`.
pub(super) fn rebuild_method_table(
    ctx: &mut LowerCtx,
    template_id: TypeId,
    instance_id: TypeId,
    fid_map: &HashMap<axle_hir::FunctionId, axle_hir::FunctionId>,
) {
    let template_table = ctx
        .naming
        .sigs
        .method_tables
        .get(&template_id)
        .cloned()
        .unwrap_or_default();
    let mut table: HashMap<String, Vec<MethodEntry>> = HashMap::new();
    for (short, entries) in template_table {
        let remapped: Vec<_> = entries
            .into_iter()
            .filter_map(|e| {
                fid_map.get(&e.function).map(|&new_fid| MethodEntry {
                    function: new_fid,
                    // An instantiation reaches exactly as far as the
                    // template it was cut from.
                    ..e
                })
            })
            .collect();
        if !remapped.is_empty() {
            table.insert(short, remapped);
        }
    }
    ctx.naming.sigs.method_tables.insert(instance_id, table);
}
