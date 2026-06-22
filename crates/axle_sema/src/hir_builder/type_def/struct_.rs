//! `StructDecl` → `HirTypeDef::Struct` lowering.

use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use axle_ast::declaration::StructDecl;
use axle_diagnostics::Span;
use axle_hir::{HirField, HirTypeDef, TypeId};

use super::{diagnose_duplicate_fields, lower_field, record_field_layout_with_vis};

pub(in crate::hir_builder) fn struct_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &StructDecl,
    span: Span,
) -> HirTypeDef {
    // Two fields with the same name leave a phantom slot and shift later
    // offsets — diagnose before lowering (own scope only).
    diagnose_duplicate_fields(ctx, decl.fields.iter().map(|f| (f.name.as_str(), f.span)));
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
            visibility: ast_field.visibility,
            is_readonly: ast_field.is_readonly,
        })
        .collect();
    record_field_layout_with_vis(ctx, id, layout);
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
    HirTypeDef::Struct {
        name: decl.name.clone(),
        fields,
        implements,
        span,
    }
}
