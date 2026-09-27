//! `StructDecl` → `HirTypeDef::Struct` lowering.

use std::collections::HashMap;

use axle_ast::declaration::StructDecl;
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirField, HirTypeDef, MethodId, TypeId};

use super::layout_decl::{self, RecordDecl};
use super::{diagnose_duplicate_fields, field_default, lower_field, record_field_layout_with_vis};
use crate::error::SemanticError;
use crate::hir_builder::annotation::Site;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use crate::hir_builder::visibility::{resolve_rung, MemberForm};

pub(in crate::hir_builder) fn struct_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &StructDecl,
    span: Span,
) -> HirTypeDef {
    // Two fields with the same name leave a phantom slot and shift later
    // offsets — diagnose before lowering (own scope only).
    diagnose_duplicate_fields(ctx, decl.fields.iter().map(|f| (f.name.as_str(), f.span)));
    // A struct default is lowered at each literal's site, so one that reads a
    // name means whatever that name means *there*. Refused at the declaration,
    // where the author can still see what they wrote.
    for field in &decl.fields {
        field_default::diagnose_non_constant_default(ctx, &decl.name, field);
    }
    let fields: Vec<HirField> = decl
        .fields
        .iter()
        .map(|f| lower_field(ctx, f, span))
        .collect();
    // Capture per-field visibility from the AST so
    // `access::field_access` can enforce the visibility rules.
    let layout: Vec<FieldLayoutEntry> = decl
        .fields
        .iter()
        .zip(&fields)
        .map(|(ast_field, hir_field)| FieldLayoutEntry {
            name: hir_field.name.clone(),
            ty: hir_field.ty.clone(),
            visibility: resolve_rung(MemberForm::Value, ast_field.visibility),
            declared_in: ctx.current_module,
            declared_by: Some(id),
            is_readonly: ast_field.is_readonly,
            default: ast_field.default.as_deref().cloned(),
        })
        .collect();
    record_field_layout_with_vis(ctx, id, layout);
    // The layout the declaration promises, if it promises one — read here, at
    // the single point the declaration is seen, rather than re-derived later
    // from a shape that no longer carries the marker.
    layout_decl::record_declared_layout(
        ctx,
        id,
        RecordDecl {
            name: &decl.name,
            extern_abi: decl.extern_abi,
            annotations: &decl.annotations,
            site: Site::Struct,
            span,
        },
    );
    // On a miss we emit the diagnostic but skip the entry — no
    // `TypeId::new(0)` sentinel leaks into the `implements` list
    // where it would silently reference whichever type owns slot 0.
    let implements = decl
        .implements
        .iter()
        .filter_map(|name| match ctx.naming.ids.lookup_type(name) {
            Some(id) => Some(id),
            None => {
                ctx.err(SemanticError::undefined_type(name, span));
                None
            }
        })
        .collect();
    let (methods, method_table) = build_struct_method_table(ctx, id, decl);
    ctx.naming.sigs.method_tables.insert(id, method_table);
    HirTypeDef::Struct {
        name: decl.name.clone(),
        fields,
        implements,
        methods,
        // A template declares its parameters here; `instantiate` mints the
        // instance with these empty and its substitution in `type_args`.
        type_params: decl.generic_params.iter().map(|p| p.name.clone()).collect(),
        type_args: Vec::new(),
        template_id: None,
        span,
    }
}

/// Pair each inherent struct method with the `FunctionId` reserved by
/// `preregister_ids::on_struct` (declaration-order-aligned in
/// `class_method_decl_fids`), producing the method-id list (`MethodId.0`
/// indexes it) and the name → `MethodEntry` overload table codegen and
/// method resolution consult. Mirrors the class path's
/// `lower_class_members`, minus the field / ctor / dtor members a struct
/// never has.
fn build_struct_method_table(
    ctx: &LowerCtx,
    id: TypeId,
    decl: &StructDecl,
) -> (Vec<FunctionId>, HashMap<String, Vec<MethodEntry>>) {
    let fids: Vec<FunctionId> = ctx
        .naming
        .sigs
        .class_method_decl_fids
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: HashMap<String, Vec<MethodEntry>> = HashMap::new();
    for (pos, m) in decl.methods.iter().enumerate() {
        let Some(fid) = fids.get(pos).copied() else {
            continue;
        };
        let meth_id = MethodId::new(method_ids.len() as u32);
        method_ids.push(fid);
        method_table
            .entry(m.name.clone())
            .or_default()
            .push(MethodEntry {
                method: meth_id,
                function: fid,
                visibility: resolve_rung(MemberForm::Value, m.visibility),
                declared_in: ctx.current_module,
            });
    }
    (method_ids, method_table)
}
