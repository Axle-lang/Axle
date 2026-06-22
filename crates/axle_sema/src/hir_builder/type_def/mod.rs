//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`,
//! `TypeAliasDecl`. The `TypeId` for each definition is allocated
//! by `build_hir`'s pre-pass; these converters receive both the
//! AST declaration and the id its stub already occupies, so the
//! returned `HirTypeDef` can be slotted in by index.
//!
//! Each declaration kind lives in its own sub-module; this module
//! re-exports the five entry points and hosts the helpers that
//! both `struct_def` and `class_def` share (`lower_field`,
//! `record_field_layout_with_vis`, `as_named`).

mod alias;
mod class;
mod enum_;
mod interface;
pub(in crate::hir_builder) mod layout;
mod struct_;

pub(in crate::hir_builder) use alias::alias_def;
pub(in crate::hir_builder) use class::class_def;
pub(in crate::hir_builder) use enum_::enum_def;
pub(in crate::hir_builder) use interface::interface_def;
pub(in crate::hir_builder) use struct_::struct_def;

use super::ctx::{FieldLayoutEntry, LowerCtx};
use super::types::resolve_type;
use crate::error::SemanticError;
use axle_ast::declaration::StructField;
use axle_diagnostics::Span;
use axle_hir::{HirField, TypeId};

/// Build the HIR field shape from a raw AST `StructField`. Shared
/// between struct and class lowering — both reach for the same
/// `(name, ty, span)` triple.
pub(super) fn lower_field(ctx: &mut LowerCtx, f: &StructField, _span: Span) -> HirField {
    HirField {
        name: f.name.clone(),
        ty: resolve_type(ctx, &f.field_type, f.span),
        span: f.span,
    }
}

/// Peel a `Named { name, .. }` AST type to its name. Returns `None`
/// for any other shape (tuple, function, etc.) — callers use that to
/// reject non-named base classes / interface references.
pub(super) fn as_named(t: &axle_ast::AxleType) -> Option<&str> {
    match t {
        axle_ast::AxleType::Named { name, .. } => Some(name),
        _ => None,
    }
}

/// Record the per-type field layout (name, HIR type, visibility)
/// so access checks and codegen can look up fields by TypeId.
/// Called from `struct_def` / `class_def` once the AST source is
/// aligned with the lowered HIR fields.
pub(super) fn record_field_layout_with_vis(
    ctx: &mut LowerCtx,
    id: TypeId,
    entries: Vec<FieldLayoutEntry>,
) {
    ctx.naming.sigs.field_layouts.insert(id, entries);
}

/// Diagnose duplicate field names within a single struct / class
/// declaration. Two fields with the same name leave a phantom slot in
/// the layout (the second is unreachable by lookup) and shift every
/// following field's offset, so the second occurrence is reported as
/// E0003 (`SemanticError::duplicate_declaration`) — the same family the
/// enum-variant and parameter checks use. Mirrors `enum_def`'s
/// `seen_names` guard, the only field-shape declaration that had it.
///
/// Scope is the *own* fields passed in: a subclass field that shadows
/// an inherited one is legal and handled by `layout::flatten_inherited_layout`,
/// so this never sees inherited names.
pub(super) fn diagnose_duplicate_fields<'a>(
    ctx: &mut LowerCtx,
    names: impl Iterator<Item = (&'a str, Span)>,
) {
    let mut seen: std::collections::HashSet<&'a str> = std::collections::HashSet::new();
    for (name, span) in names {
        if !seen.insert(name) {
            ctx.err(SemanticError::duplicate_declaration(name, span));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{
        EnumDecl, EnumVariant, Mutability, StructDecl, StructField, TypeAliasDecl, Visibility,
    };
    use axle_ast::AxleType;
    use axle_hir::{HirType, HirTypeDef};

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
            is_readonly: false,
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
            backing: None,
            variants: vec![
                EnumVariant {
                    name: "Red".into(),
                    fields: vec![],
                    discriminant: None,
                    span: sp(),
                },
                EnumVariant {
                    name: "Rgb".into(),
                    fields: vec![AxleType::I32, AxleType::I32, AxleType::I32],
                    discriminant: None,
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
