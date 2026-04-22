//! `"a" + "b"` / string interpolation lowering. Audit §9.3 Class 3.
//!
//! Routes through [`AbiResolver`] so custom stdlibs can override the
//! concat symbol via `StdlibMetadata::internal_functions`. Folds
//! chains of `+` left-to-right — one runtime call per `+`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::HirCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::stdlib_metadata::InternalRole;
use axle_hir::HirExpr;
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

pub(super) fn string_concat<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if parts.is_empty() {
        // Invariant: HIR's `StringConcat` is produced from `a + b` or
        // interpolation, which always has ≥ 2 operands. The empty case
        // isn't representable in source syntax; if it ever surfaces
        // here we hand back a null pointer rather than a runtime call.
        return Ok(cg
            .context
            .ptr_type(inkwell::AddressSpace::default())
            .const_null()
            .into());
    }
    let mut acc = cg.lower_expr(&parts[0])?;
    for rest in &parts[1..] {
        let next = cg.lower_expr(rest)?;
        acc = emit_pair(cg, acc, next)?;
    }
    Ok(acc)
}

/// Declare (idempotent) + call the runtime's
/// `__axle_stdlib_io___string_concat(i8*, i8*) -> i8*`.
fn emit_pair<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ffi_name = AbiResolver::new(&cg.stdlib_meta)
        .resolve_internal(InternalRole::StringConcat)?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let ret_ty = ptr_ty.as_basic_type_enum();
    RuntimeCall::new(cg, &ffi_name, RuntimeReturn::Basic(ret_ty))
        .arg(
            a.into(),
            inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty),
        )
        .arg(
            b.into(),
            inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty),
        )
        .build(labels::LL_STR_CONCAT)?
        .ok_or_else(|| CodegenError::Internal {
            message: "string_concat runtime call returned void — expected ptr".into(),
        })
}
