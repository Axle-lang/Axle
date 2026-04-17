//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`,
//! `TypeAliasDecl`. The `TypeId` for each definition is allocated
//! by `build_hir`'s pre-pass; these converters receive both the
//! AST declaration and the id its stub already occupies, so the
//! returned `HirTypeDef` can be slotted in by index.

use super::ctx::SemaCtx;
use super::types::resolve_type;
use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, InterfaceDecl, StructDecl, StructField, TypeAliasDecl,
};
use axle_common::Span;
use axle_hir::{
    FunctionId, HirEnumVariant, HirField, HirInterfaceMethod, HirParameter, HirTypeDef,
};

pub fn struct_def(ctx: &mut SemaCtx, decl: &StructDecl, span: Span) -> HirTypeDef {
    let fields = decl
        .fields
        .iter()
        .map(|f| lower_field(ctx, f, span))
        .collect();
    let implements = decl
        .implements
        .iter()
        .map(|name| {
            ctx.types_by_name
                .get(name)
                .copied()
                .unwrap_or(axle_hir::TypeId::new(0))
        })
        .collect();
    HirTypeDef::Struct {
        name: decl.name.clone(),
        fields,
        implements,
    }
}

pub fn class_def(ctx: &mut SemaCtx, decl: &ClassDecl, span: Span) -> HirTypeDef {
    let mut fields = Vec::new();
    let mut method_ids = Vec::new();
    for member in &decl.members {
        match member {
            ClassMember::Field(f) => fields.push(lower_field(ctx, f, span)),
            ClassMember::Method(m) => {
                // Method bodies are compiled into top-level HirFunction
                // entries, addressed here by their FunctionId. The id
                // was allocated by the pre-pass under the method's
                // mangled name `Class::method` — fall back to 0 if we
                // can't find it (unknown name in the table).
                let key = format!("{}::{}", decl.name, m.name);
                let id = ctx
                    .functions_by_name
                    .get(&key)
                    .copied()
                    .unwrap_or(FunctionId::new(0));
                method_ids.push(id);
            }
            // Constructor / destructor lowering is a follow-up; for
            // now we drop them — the legacy passes still handle them.
            ClassMember::Constructor(_) | ClassMember::Destructor(_) => {}
        }
    }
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
    fn struct_with_two_fields() {
        let mut ctx = SemaCtx::new();
        let decl = StructDecl {
            name: "Point".into(),
            fields: vec![field("x", AxleType::I32), field("y", AxleType::I32)],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };
        let def = struct_def(&mut ctx, &decl, sp());
        let HirTypeDef::Struct { name, fields, .. } = def else {
            panic!();
        };
        assert_eq!(name, "Point");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].ty, HirType::I32);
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
