//! AST type declarations → `HirTypeDef`.
//!
//! Handles `StructDecl`, `ClassDecl`, `TraitDecl`, `EnumDecl`,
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
mod class_inherit;
mod class_methods;
mod enum_;
mod field_default;
pub(in crate::hir_builder) mod layout;
mod layout_decl;
mod struct_;
mod supertypes;
mod trait_def;
mod trait_default;
mod trait_default_carry;
mod trait_default_metadata;
mod trait_default_value;
mod trait_impl;
mod trait_source;
mod when_methods;

use std::collections::HashSet;

pub(in crate::hir_builder) use alias::alias_def;
pub(in crate::hir_builder) use class::{class_body, class_def, exception_body, exception_def};
pub(in crate::hir_builder) use class_inherit::lower_class_inheritance;
pub(in crate::hir_builder) use class_methods::{class_methods, Diagnostics};
pub(in crate::hir_builder) use enum_::{build_enum_method_table, enum_def};
pub(in crate::hir_builder) use struct_::{build_struct_method_table, struct_def};
pub(in crate::hir_builder) use trait_def::trait_def;
pub(in crate::hir_builder) use trait_default::{
    fill_trait_default_bodies, reserve_trait_default_grafts,
};
pub(in crate::hir_builder) use trait_default_value::{
    fill_enum_default_bodies, fill_struct_default_bodies, reserve_enum_default_grafts,
    reserve_struct_default_grafts,
};
pub(in crate::hir_builder) use trait_impl::TraitImplLowering;
pub(crate) use trait_source::record_trait_source;
pub(in crate::hir_builder) use when_methods::lower_when_methods;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_ast::declaration::StructField;
use axle_ast::types::AxleType;
use axle_hir::program::HirField;

use super::ctx::{FieldLayoutEntry, LowerCtx};
use super::types::resolve_type;
use crate::error::SemanticError;

/// Build the HIR field shape from a raw AST `StructField`. Shared
/// between struct and class lowering — both reach for the same
/// `(name, ty, span)` triple.
pub(super) fn lower_field(ctx: &mut LowerCtx, f: &StructField, _span: Span) -> HirField {
    HirField {
        name: f.name.clone(),
        ty: resolve_type(ctx, &f.field_type, f.span),
        span: f.span,
        visibility: ast_visibility_to_hir(f.visibility),
    }
}

/// Carry the source-declared field visibility onto the HIR field, so
/// the stdlib metadata export records the true value and the field-
/// access / field-write visibility checks can enforce it. Defined here
/// (sema depends on both `axle_ast` and `axle_hir`) — the HIR type carries
/// its own `axle_hir_core::naming::Visibility` rather than `axle_ast::declaration::Visibility`,
/// keeping the dependency direction one-way (`axle_hir` never depends on
/// `axle_ast`, though both are base crates).
/// The HIR's three crans are coarser than the source ladder on purpose:
/// this enum is the one serialised into `stdlib_meta.bin`, and its
/// `Private` answers a different question — whether a member is a
/// `__`-prefixed helper. A field that reaches its file or its
/// crate is not that, so both flatten to `Public` here; the finer answer
/// is read from `axle_ast::declaration::Visibility`, which sema keeps.
pub(crate) fn ast_visibility_to_hir(
    v: axle_ast::declaration::Visibility,
) -> axle_hir_core::naming::Visibility {
    match v {
        axle_ast::declaration::Visibility::Public
        | axle_ast::declaration::Visibility::File
        | axle_ast::declaration::Visibility::Crate => axle_hir_core::naming::Visibility::Public,
        axle_ast::declaration::Visibility::Derived => axle_hir_core::naming::Visibility::Derived,
        axle_ast::declaration::Visibility::Private => axle_hir_core::naming::Visibility::Private,
    }
}

/// Peel a `Named { name, .. }` AST type to its name. Returns `None`
/// for any other shape (tuple, function, etc.) — callers use that to
/// reject non-named base classes / trait references.
pub(super) fn as_named(t: &axle_ast::types::AxleType) -> Option<&str> {
    match t {
        AxleType::Named { name, .. } => Some(name),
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
    let mut seen: HashSet<&'a str> = HashSet::new();
    for (name, span) in names {
        if !seen.insert(name) {
            ctx.err(SemanticError::duplicate_declaration(name, span));
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::HirType;

    use axle_ast::declaration::{
        EnumDecl, EnumVariant, Mutability, RawConversion, StructDecl, StructField, TypeAliasDecl,
        Visibility,
    };
    use axle_ast::types::AxleType;
    use axle_hir::program::HirTypeDef;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn field(name: &str, ty: AxleType) -> StructField {
        StructField {
            is_static: false,
            name: name.into(),
            field_type: ty,
            annotations: vec![],
            visibility: Visibility::Public,
            mutability: Mutability::Mutable,
            is_readonly: false,
            default: None,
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
            extern_abi: None,
            annotations: vec![],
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
            implements: vec![],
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
            methods: vec![],
            raw_conversion: RawConversion::NotOffered,
        };
        let def = enum_def(&mut ctx, TypeId::new(3), &decl, sp());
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

    #[test]
    fn test_struct_def_duplicate_field_emits_e0003() {
        let mut ctx = LowerCtx::new();
        let decl = StructDecl {
            name: "Dup".into(),
            // Two fields named `x` — the second is a phantom slot.
            fields: vec![field("x", AxleType::I32), field("x", AxleType::F64)],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
            extern_abi: None,
            annotations: vec![],
        };
        let _ = struct_def(&mut ctx, TypeId::new(3), &decl, sp());
        let errs = ctx.take_errors();
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0003),
            "expected E0003 for the duplicate field, got {errs:?}"
        );
    }

    #[test]
    fn test_enum_def_duplicate_variant_emits_e0003() {
        let mut ctx = LowerCtx::new();
        let decl = EnumDecl {
            name: "Bad".into(),
            backing: None,
            implements: vec![],
            variants: vec![
                EnumVariant {
                    name: "A".into(),
                    fields: vec![],
                    discriminant: None,
                    span: sp(),
                },
                EnumVariant {
                    name: "A".into(),
                    fields: vec![],
                    discriminant: None,
                    span: sp(),
                },
            ],
            methods: vec![],
            raw_conversion: RawConversion::NotOffered,
        };
        let _ = enum_def(&mut ctx, TypeId::new(3), &decl, sp());
        let errs = ctx.take_errors();
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0003),
            "expected E0003 for the duplicate enum variant, got {errs:?}"
        );
    }

    #[test]
    fn test_trait_def_non_trait_supertype_emits_e0001() {
        use axle_ast::declaration::TraitDecl;
        let mut ctx = LowerCtx::new();
        // `trait Foo : i32` — a scalar supertype is illegal.
        let decl = TraitDecl {
            name: "Foo".into(),
            generic_params: vec![],
            supertraits: vec![AxleType::I32],
            methods: vec![],
            annotations: vec![],
            span: sp(),
        };
        let def = trait_def(&mut ctx, TypeId::new(1), &decl, sp());
        let HirTypeDef::Trait { extends, .. } = def else {
            panic!();
        };
        // The illegal supertype is dropped, not retained.
        assert!(extends.is_empty());
        let errs = ctx.take_errors();
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0001),
            "expected E0001 for the non-trait supertype, got {errs:?}"
        );
    }
}
