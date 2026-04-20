//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`,
//! `TypeAliasDecl`. The `TypeId` for each definition is allocated
//! by `build_hir`'s pre-pass; these converters receive both the
//! AST declaration and the id its stub already occupies, so the
//! returned `HirTypeDef` can be slotted in by index.

use super::ctx::{FieldLayoutEntry, MethodEntry, SemaCtx};
use super::types::resolve_type;
use crate::error::SemanticError;
use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, InterfaceDecl, StructDecl, StructField, TypeAliasDecl,
};
use axle_common::Span;
use axle_hir::{
    naming, FunctionId, HirEnumVariant, HirField, HirInterfaceMethod, HirParameter, HirTypeDef,
    MethodId, TypeId,
};

pub fn struct_def(
    ctx: &mut SemaCtx,
    id: TypeId,
    decl: &StructDecl,
    span: Span,
) -> HirTypeDef {
    let fields: Vec<HirField> = decl
        .fields
        .iter()
        .map(|f| lower_field(ctx, f, span))
        .collect();
    // S.12b: capture per-field visibility from the AST so
    // `access::field_access` can enforce the audit §12 rules.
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
    let implements = decl
        .implements
        .iter()
        .map(|name| {
            match ctx.types_by_name.get(name).copied() {
                Some(id) => id,
                None => {
                    ctx.err(SemanticError::undefined_type(name, span));
                    TypeId::new(0)
                }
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
    ctx: &mut SemaCtx,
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
                let fn_id = ctx
                    .functions_by_name
                    .get(&key)
                    .copied()
                    .expect("pre-pass registers every class method");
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
                let fn_id = ctx
                    .functions_by_name
                    .get(&key)
                    .copied()
                    .expect("pre-pass registers every class constructor");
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
                let fn_id = ctx
                    .functions_by_name
                    .get(&key)
                    .copied()
                    .expect("pre-pass registers every class destructor");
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
    ctx.method_tables.insert(id, method_table);
    ctx.class_type_ids.insert(id);

    let base = decl
        .base_class
        .as_ref()
        .and_then(|t| as_named(t).and_then(|n| ctx.types_by_name.get(n).copied()));
    let interfaces = decl
        .interfaces
        .iter()
        .filter_map(|t| as_named(t).and_then(|n| ctx.types_by_name.get(n).copied()))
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

fn record_field_layout(ctx: &mut SemaCtx, id: TypeId, fields: &[HirField]) {
    // MVP: we don't have the AST `Visibility` for every caller
    // (struct_def passes hir fields already lowered). `record_field_layout_with_vis`
    // below is the real path; this shim defaults to Public for
    // backwards compatibility with callers that haven't threaded
    // the visibility through yet.
    let entries = fields
        .iter()
        .map(|f| FieldLayoutEntry {
            name: f.name.clone(),
            ty: f.ty.clone(),
            visibility: axle_ast::Visibility::Public,
        })
        .collect();
    ctx.field_layouts.insert(id, entries);
}

/// Preferred over `record_field_layout` — takes the AST fields
/// alongside the HIR ones so `FieldLayoutEntry.visibility` is
/// faithful. Called from `struct_def` / `class_def` now that both
/// have the AST source handy.
fn record_field_layout_with_vis(
    ctx: &mut SemaCtx,
    id: TypeId,
    entries: Vec<FieldLayoutEntry>,
) {
    ctx.field_layouts.insert(id, entries);
}

pub fn interface_def(ctx: &mut SemaCtx, decl: &InterfaceDecl, _span: Span) -> HirTypeDef {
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

pub fn enum_def(ctx: &mut SemaCtx, decl: &EnumDecl, _span: Span) -> HirTypeDef {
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

pub fn alias_def(ctx: &mut SemaCtx, decl: &TypeAliasDecl, span: Span) -> HirTypeDef {
    HirTypeDef::Alias {
        name: decl.name.clone(),
        target: resolve_type(ctx, &decl.target, span),
    }
}

fn lower_field(ctx: &mut SemaCtx, f: &StructField, _span: Span) -> HirField {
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
        let mut ctx = SemaCtx::new();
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
        let layout = ctx.field_layouts.get(&id).unwrap();
        assert_eq!(layout.len(), 2);
        assert_eq!(layout[0].name, "x");
        assert_eq!(layout[1].name, "y");
    }

    #[test]
    fn enum_with_variants() {
        let mut ctx = SemaCtx::new();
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
        let mut ctx = SemaCtx::new();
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
