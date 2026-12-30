//! `StructDecl` → `HirTypeDef::Struct` lowering.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, MethodId, TypeId};

use axle_ast::declaration::{HasGenericParams, StructDecl};
use axle_hir::program::{HirField, HirTypeDef};

use super::layout_decl::{self, RecordDecl};
use super::{diagnose_duplicate_fields, field_default, lower_field, record_field_layout_with_vis};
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
            inherited_from: None,
            is_readonly: ast_field.is_readonly,
            default: ast_field.default.as_deref().cloned(),
        })
        .collect();
    record_field_layout_with_vis(ctx, id, layout);
    let default_scope = field_default::declaring_scope_of(ctx, &decl.fields);
    ctx.naming.sigs.default_scopes.insert(id, default_scope);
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
    let traits = decl
        .traits
        .iter()
        .filter_map(|name| match ctx.naming.ids.lookup_type(name) {
            Some(id) => Some(id),
            None => {
                let unknown = ctx.naming.ids.undefined_type(name, span);
                ctx.err(unknown);
                None
            }
        })
        .collect();
    let (methods, method_table) = build_struct_method_table(ctx, id, decl);
    ctx.naming.sigs.method_tables.insert(id, method_table);
    HirTypeDef::Struct {
        name: decl.name.clone(),
        fields,
        traits,
        methods,
        // A template declares its parameters here; `instantiate` mints the
        // instance with these empty and its substitution in `type_args`.
        type_params: decl.generic_param_names(),
        type_args: Vec::new(),
        template_id: None,
        span,
    }
}

/// Pair each inherent struct method with the `FunctionId` reserved by
/// `preregister_ids::on_struct` (declaration-order-aligned in
/// `class_method_decl_fids`), producing the method-id list (`MethodId`
/// indexes it) and the name → `MethodEntry` overload table codegen and
/// method resolution consult. Mirrors the class path's
/// `lower_class_members`, minus the field / ctor / dtor members a struct
/// never has.
pub(in crate::hir_builder) fn build_struct_method_table(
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
        let meth_id = MethodId::at(method_ids.len());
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
