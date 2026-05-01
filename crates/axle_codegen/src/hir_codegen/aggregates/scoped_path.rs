//! `Namespace::name` resolution — enum variants today,
//! associated constants reserved for future work.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_hir::{HirTypeDef, TypeId};
use inkwell::values::BasicValueEnum;

/// `ScopedPath { namespace, name }` — enum variant access.
///
/// The variant index comes from the enum definition registered on
/// `HirProgram.types` — look up `name` in the enum's `variants`
/// list and emit its position as an `i32`.
///
/// Associated constants on a non-enum (`SomeClass::CONST_NAME`)
/// are still future work; that path surfaces as an internal error
/// rather than silently returning zero.
pub(in crate::hir_codegen) fn scoped_path<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    namespace: TypeId,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let def = cg
        .hir
        .types
        .iter()
        .find(|(id, _)| *id == namespace)
        .map(|(_, d)| d);
    let variants = match def {
        Some(HirTypeDef::Enum { variants, .. }) => variants,
        _ => return Err(internal_err(msg::scoped_path_not_enum(namespace))),
    };
    let idx = variants
        .iter()
        .position(|v| v.name == name)
        .ok_or_else(|| internal_err(msg::scoped_path_unknown_variant(name, namespace)))?
        as u64;
    Ok(cg.context.i32_type().const_int(idx, false).into())
}
