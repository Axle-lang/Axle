//! Declare LLVM struct types for each user-defined type in the HIR.
//!
//! Runs before function signature declaration so
//! `function::declare` can reference `User(TypeId)` in parameter
//! and return types. Declaration is two-phase to handle
//! self-referential / mutually-recursive layouts:
//!
//!   1. Create an **opaque** named struct for every type id.
//!      This gives every reference a resolvable LLVM type even
//!      before its fields are known.
//!   2. Walk back over the types and `set_body` on each with the
//!      concrete field LLVM types. Pointer fields already resolve
//!      to an opaque LLVM pointer, so the fixup is trivially
//!      sound.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::{HirField, HirProgram, HirTypeDef};
use inkwell::types::{BasicType, BasicTypeEnum};

pub(super) fn declare_all<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    hir: &HirProgram,
) -> Result<(), CodegenError> {
    // Phase 1 — one opaque named struct per type id, so Phase 2 can
    // reference any `User(TypeId)` (including self- and mutually-
    // recursive layouts) before its body is known.
    for (id, def) in &hir.types {
        let st = cg
            .context
            .opaque_struct_type(&crate::labels::ll_user_struct_name(type_name(def)));
        cg.mcg.type_mapper.register_user_type(id.0, st);
    }
    // Phase 2 — set each concrete body. Interfaces carry no stored
    // fields (vtable lowering is a later pass) and stay opaque; every
    // other variant resolves its Phase-1 struct and fills it.
    for (id, def) in &hir.types {
        let Some(body) = body_field_types(cg, def)? else {
            continue;
        };
        cg.mcg
            .type_mapper
            .user_type(id.0)
            .ok_or_else(|| internal_err(msg::opaque_struct_missing(def_kind(def), *id)))?
            .set_body(&body, false);
    }
    Ok(())
}

/// LLVM field types for a type def's body, or `None` when the type is
/// left opaque (interfaces). Field order is preserved so
/// `HirFieldExpr.index` stays a 0-based user-visible offset.
///
/// Per variant: `Class` appends the trailing hidden `__type_id : i32`
/// RTTI slot (its offset / read / write are owned by `rtti_tag`);
/// `Enum` is a lone tag at its backing width (see `aggregates::scoped_path`);
/// `Alias` wraps its resolved target in a single field so LLVM has a
/// concrete layout even though `types::map` resolves the alias directly.
fn body_field_types<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    def: &HirTypeDef,
) -> Result<Option<Vec<BasicTypeEnum<'ctx>>>, CodegenError> {
    let body = match def {
        HirTypeDef::Struct { fields, .. } => map_field_types(cg, fields)?,
        HirTypeDef::Class { fields, .. } => {
            let mut tys = map_field_types(cg, fields)?;
            tys.push(cg.context.i32_type().as_basic_type_enum());
            tys
        }
        HirTypeDef::Enum { backing, .. } => vec![cg.mcg.type_mapper.map(backing)?],
        HirTypeDef::Alias { target, .. } => vec![cg.mcg.type_mapper.map(target)?],
        HirTypeDef::Interface { .. } => return Ok(None),
    };
    Ok(Some(body))
}

/// Map each `HirField` to its LLVM type, in declaration order.
fn map_field_types<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    fields: &[HirField],
) -> Result<Vec<BasicTypeEnum<'ctx>>, CodegenError> {
    fields
        .iter()
        .map(|f| cg.mcg.type_mapper.map(&f.ty))
        .collect()
}

/// Variant label for the `opaque_struct_missing` diagnostic — matches
/// the per-variant wording the resolver previously emitted inline.
fn def_kind(def: &HirTypeDef) -> &'static str {
    match def {
        HirTypeDef::Struct { .. } => "record",
        HirTypeDef::Class { .. } => "class",
        HirTypeDef::Enum { .. } => "enum",
        HirTypeDef::Alias { .. } => "alias",
        HirTypeDef::Interface { .. } => "interface",
    }
}

fn type_name(def: &HirTypeDef) -> &str {
    match def {
        HirTypeDef::Struct { name, .. }
        | HirTypeDef::Class { name, .. }
        | HirTypeDef::Interface { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name,
    }
}
