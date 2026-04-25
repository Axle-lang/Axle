//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`,
//! `TypeAliasDecl`. The `TypeId` for each definition is allocated
//! by `build_hir`'s pre-pass; these converters receive both the
//! AST declaration and the id its stub already occupies, so the
//! returned `HirTypeDef` can be slotted in by index.

use super::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use super::types::resolve_type;
use crate::error::SemanticError;
use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, InterfaceDecl, StructDecl, StructField, TypeAliasDecl,
};
use axle_diagnostics::Span;
use axle_hir::{
    naming, FunctionId, HirEnumVariant, HirField, HirInterfaceMethod, HirParameter, HirTypeDef,
    MethodId, TypeId,
};

pub fn struct_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &StructDecl,
    span: Span,
) -> HirTypeDef {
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
        })
        .collect();
    record_field_layout_with_vis(ctx, id, layout);
    // On a miss we emit the diagnostic but skip the entry — no
    // `TypeId::new(0)` sentinel leaks into the `implements` list
    // where it would silently reference whichever type owns slot 0.
    let implements = decl
        .implements
        .iter()
        .filter_map(|name| match ctx.naming.ids.types_by_name.get(name).copied() {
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
    }
}

pub fn class_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &ClassDecl,
    span: Span,
) -> HirTypeDef {
    let mut fields: Vec<HirField> = Vec::new();
    // S.12b — capture visibility alongside the HIR layout.
    let mut layout: Vec<FieldLayoutEntry> = Vec::new();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: std::collections::HashMap<String, MethodEntry> =
        std::collections::HashMap::new();

    for member in &decl.members {
        match member {
            ClassMember::Field(f) => {
                let hir_field = lower_field(ctx, f, span);
                layout.push(FieldLayoutEntry {
                    name: hir_field.name.clone(),
                    ty: hir_field.ty.clone(),
                    visibility: f.visibility,
                });
                fields.push(hir_field);
            }
            ClassMember::Method(m) => {
                let key = naming::qualify(&decl.name, &m.name);
                let Some(fn_id) = ctx.naming.ids.functions_by_name.get(&key).copied() else {
                    ctx.err(SemanticError::pre_pass_missing(
                        &format!("class method `{}`", key),
                        span,
                    ));
                    continue;
                };
                let meth_id = MethodId::new(method_ids.len() as u32);
                method_ids.push(fn_id);
                method_table.insert(
                    m.name.clone(),
                    MethodEntry {
                        method: meth_id,
                        function: fn_id,
                    },
                );
            }
            ClassMember::Constructor(_) => {
                let key = axle_hir::naming::ctor_of(&decl.name);
                let Some(fn_id) = ctx.naming.ids.functions_by_name.get(&key).copied() else {
                    ctx.err(crate::error::SemanticError::pre_pass_missing(
                        &format!("constructor `{}`", key),
                        span,
                    ));
                    continue;
                };
                let meth_id = MethodId::new(method_ids.len() as u32);
                method_ids.push(fn_id);
                method_table.insert(
                    axle_hir::naming::CTOR_NAME.to_string(),
                    MethodEntry {
                        method: meth_id,
                        function: fn_id,
                    },
                );
            }
            ClassMember::Destructor(_) => {
                let key = axle_hir::naming::dtor_of(&decl.name);
                let Some(fn_id) = ctx.naming.ids.functions_by_name.get(&key).copied() else {
                    ctx.err(crate::error::SemanticError::pre_pass_missing(
                        &format!("destructor `{}`", key),
                        span,
                    ));
                    continue;
                };
                let meth_id = MethodId::new(method_ids.len() as u32);
                method_ids.push(fn_id);
                method_table.insert(
                    axle_hir::naming::DTOR_NAME.to_string(),
                    MethodEntry {
                        method: meth_id,
                        function: fn_id,
                    },
                );
            }
        }
    }

    record_field_layout_with_vis(ctx, id, layout);
    ctx.naming.sigs.method_tables.insert(id, method_table);
    ctx.naming.sigs.class_type_ids.insert(id);

    let base = decl
        .base_class
        .as_ref()
        .and_then(|t| as_named(t).and_then(|n| ctx.naming.ids.types_by_name.get(n).copied()));
    let interfaces = decl
        .interfaces
        .iter()
        .filter_map(|t| as_named(t).and_then(|n| ctx.naming.ids.types_by_name.get(n).copied()))
        .collect();
    HirTypeDef::Class {
        name: decl.name.clone(),
        is_abstract: decl.is_abstract,
        base,
        interfaces,
        fields,
        methods: method_ids,
    }
}

/// Record the per-type field layout (name, HIR type, visibility)
/// so access checks and codegen can look up fields by TypeId.
/// Called from `struct_def` / `class_def` once the AST source is
/// aligned with the lowered HIR fields.
fn record_field_layout_with_vis(
    ctx: &mut LowerCtx,
    id: TypeId,
    entries: Vec<FieldLayoutEntry>,
) {
    ctx.naming.sigs.field_layouts.insert(id, entries);
}

pub fn interface_def(ctx: &mut LowerCtx, decl: &InterfaceDecl, _span: Span) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| {
            let params: Vec<HirParameter> = m
                .params
                .iter()
                .map(|p| HirParameter {
                    id: ctx.alloc_param_id(),
                    name: p.name.clone(),
                    ty: resolve_type(ctx, &p.param_type, p.span),
                    ownership: p.ownership.clone(),
                    span: p.span,
                })
                .collect();
            let return_type = resolve_type(ctx, &m.return_type, m.span);
            let throws = m
                .throws
                .iter()
                .map(|t| resolve_type(ctx, t, m.span))
                .collect();
            HirInterfaceMethod {
                name: m.name.clone(),
                params,
                return_type,
                throws,
                span: m.span,
            }
        })
        .collect();
    HirTypeDef::Interface {
        name: decl.name.clone(),
        methods,
    }
}

pub fn enum_def(ctx: &mut LowerCtx, decl: &EnumDecl, _span: Span) -> HirTypeDef {
    let variants = decl
        .variants
        .iter()
        .map(|v| HirEnumVariant {
            name: v.name.clone(),
            fields: v
                .fields
                .iter()
                .map(|t| resolve_type(ctx, t, v.span))
                .collect(),
            span: v.span,
        })
        .collect();
    HirTypeDef::Enum {
        name: decl.name.clone(),
        variants,
    }
}

pub fn alias_def(ctx: &mut LowerCtx, decl: &TypeAliasDecl, span: Span) -> HirTypeDef {
    HirTypeDef::Alias {
        name: decl.name.clone(),
        target: resolve_type(ctx, &decl.target, span),
    }
}

fn lower_field(ctx: &mut LowerCtx, f: &StructField, _span: Span) -> HirField {
    HirField {
        name: f.name.clone(),
        ty: resolve_type(ctx, &f.field_type, f.span),
        span: f.span,
    }
}

fn as_named(t: &axle_ast::AxleType) -> Option<&str> {
    match t {
        axle_ast::AxleType::Named { name, .. } => Some(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{EnumVariant, Mutability, StructField};
    // `Visibility` is re-exported from `axle_ast::declaration`.
    use axle_ast::declaration::Visibility;
    use axle_ast::AxleType;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn field(name: &str, ty: AxleType) -> StructField {
        StructField {
            name: name.into(),
            field_type: ty,
            annotations: vec![],
            visibility: Visibility::Public,
            is_shared: false,
            mutability: Mutability::Mutable,
            is_volatile: false,
            span: sp(),
        }
    }

    #[test]
    fn struct_with_two_fields_records_layout() {
        let mut ctx = LowerCtx::new();
        let decl = StructDecl {
            name: "Point".into(),
            fields: vec![field("x", AxleType::I32), field("y", AxleType::I32)],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };
        let id = TypeId::new(3);
        let def = struct_def(&mut ctx, id, &decl, sp());
        let HirTypeDef::Struct { name, fields, .. } = def else {
            panic!();
        };
        assert_eq!(name, "Point");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].ty, HirType::I32);
        // Layout registered under `id`.
        let layout = ctx.naming.sigs.field_layouts.get(&id).unwrap();
        assert_eq!(layout.len(), 2);
        assert_eq!(layout[0].name, "x");
        assert_eq!(layout[1].name, "y");
    }

    #[test]
    fn enum_with_variants() {
        let mut ctx = LowerCtx::new();
        let decl = EnumDecl {
            name: "Color".into(),
            variants: vec![
                EnumVariant {
                    name: "Red".into(),
                    fields: vec![],
                    span: sp(),
                },
                EnumVariant {
                    name: "Rgb".into(),
                    fields: vec![AxleType::I32, AxleType::I32, AxleType::I32],
                    span: sp(),
                },
            ],
        };
        let def = enum_def(&mut ctx, &decl, sp());
        let HirTypeDef::Enum { variants, .. } = def else {
            panic!();
        };
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[1].fields.len(), 3);
    }

    #[test]
    fn alias_resolves_target() {
        let mut ctx = LowerCtx::new();
        let decl = TypeAliasDecl {
            name: "Word".into(),
            target: AxleType::I32,
        };
        let def = alias_def(&mut ctx, &decl, sp());
        let HirTypeDef::Alias { target, .. } = def else {
            panic!();
        };
        assert_eq!(target, HirType::I32);
    }
}
