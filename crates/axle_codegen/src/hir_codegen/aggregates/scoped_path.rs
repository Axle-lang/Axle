//! `Namespace::name` resolution — enum variants today,
//! associated constants reserved for future work.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use axle_hir::{HirTypeDef, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

/// `ScopedPath { namespace, name }` — enum variant access.
///
/// Look up `name` in the enum's `variants` list and emit its
/// sema-stamped **discriminant** (the runtime tag) as a constant of the
/// enum's **backing** integer width. Codegen only transcribes the value
/// sema decided — it never re-derives it from the variant's position.
///
/// Associated constants on a non-enum (`SomeClass::CONST_NAME`)
/// are still future work; that path surfaces as an internal error
/// rather than silently returning zero.
pub(in crate::hir_codegen) fn scoped_path<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    namespace: TypeId,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // `HirProgram::type_def` is O(1) (`types[id.0 as usize].1`).
    let (variants, backing) = match cg.hir.type_def(namespace) {
        HirTypeDef::Enum {
            variants, backing, ..
        } => (variants, backing),
        _ => return Err(internal_err(msg::scoped_path_not_enum(namespace))),
    };
    let variant = variants
        .iter()
        .find(|v| v.name == name)
        .ok_or_else(|| internal_err(msg::scoped_path_unknown_variant(name, namespace)))?;
    let BasicTypeEnum::IntType(int_ty) = cg.mcg.type_mapper.map(backing)? else {
        return Err(internal_err(msg::enum_backing_not_int(namespace)));
    };
    // `discriminant as u64` reinterprets a negative tag's two's-complement
    // bits; `const_int` truncates to the backing width, so the comparison
    // against this variant in `match` sees the same bit pattern.
    Ok(int_ty.const_int(variant.discriminant as u64, false).into())
}
