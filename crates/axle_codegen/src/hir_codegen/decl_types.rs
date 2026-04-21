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

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirProgram, HirTypeDef};
use inkwell::types::BasicType;

pub(super) fn declare_all<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    hir: &HirProgram,
) -> Result<(), CodegenError> {
    // Phase 1 — create opaque named structs for every type id.
    for (id, def) in &hir.types {
        let name = type_name(def);
        let st = cg.context.opaque_struct_type(&format!("T.{}", name));
        cg.type_mapper.register_user_type(id.0, st);
    }
    // Phase 2 — fill bodies.
    for (id, def) in &hir.types {
        match def {
            HirTypeDef::Struct { fields, .. } | HirTypeDef::Class { fields, .. } => {
                let st = cg
                    .type_mapper
                    .user_type(id.0)
                    .ok_or_else(|| CodegenError::Internal {
                        message: format!("opaque struct for TypeId({}) not registered", id.0),
                    })?;
                let mut field_tys = Vec::with_capacity(fields.len());
                for f in fields {
                    field_tys.push(cg.type_mapper.map(&f.ty)?);
                }
                st.set_body(&field_tys, false);
            }
            HirTypeDef::Interface { .. } => {
                // Interfaces have no stored fields at the moment — vtable
                // lowering is a later pass. Leave the struct opaque.
            }
            HirTypeDef::Enum { .. } => {
                // Enums are represented as an i32 tag today (see
                // `aggregates::scoped_path`). The opaque struct is
                // kept but unused.
                let st = cg
                    .type_mapper
                    .user_type(id.0)
                    .ok_or_else(|| CodegenError::Internal {
                        message: format!("opaque struct for enum TypeId({}) missing", id.0),
                    })?;
                st.set_body(&[cg.context.i32_type().as_basic_type_enum()], false);
            }
            HirTypeDef::Alias { target, .. } => {
                // Aliases resolve via `types::map`; the opaque slot
                // stays unused but populated with a single-field
                // wrapper so LLVM has something concrete.
                let st = cg
                    .type_mapper
                    .user_type(id.0)
                    .ok_or_else(|| CodegenError::Internal {
                        message: format!("opaque struct for alias TypeId({}) missing", id.0),
                    })?;
                let inner = cg.type_mapper.map(target)?;
                st.set_body(&[inner], false);
            }
        }
    }
    Ok(())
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
