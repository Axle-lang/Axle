//! `obj.field` (eager) and `obj?.field` (null-guarded) lowering.
//!
//! Both shapes share the struct-GEP pattern; `safe_field` adds the
//! null check + branchy load-into-slot dance described in its
//! doc-comment. Read-only — writes through `Field` go through
//! `assignment::lvalue` instead.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType, TypeId};
use inkwell::values::BasicValueEnum;

/// `obj.field` — receiver must resolve to a value-or-pointer of a
/// user type. We GEP at the given field index on the struct layout
/// registered for `origin`, then load.
pub(in crate::hir_codegen) fn field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: TypeId,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .type_mapper
        .user_type(origin.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(origin)))?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    let gep = cg
        .builder
        .build_struct_gep(st, recv_ptr, index, &labels::ll_field_gep(index))?;
    let llvm_ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(llvm_ty, gep, labels::LL_FIELD_LOAD)
        .map_err(Into::into)
}

/// `obj?.field` — null-guarded field access. Lowering shape:
/// ```text
///    recv_ptr = lower(receiver)
///    is_null  = recv_ptr == null
///    slot     = alloca(NullableT)  // zero-initialised in entry
///    if is_null branch → safe.null  (leave slot at null)
///    else branch        → safe.load (GEP + load + store into slot)
///    merge branch        → load slot
/// ```
///
/// Requires the field's LLVM representation to be pointer-shaped —
/// `Nullable<T>` lowers to `opaque_ptr` per `HirTypeMapper::map`.
/// Returns `Unsupported` for a safe-read of a scalar field so the
/// user sees a clean diagnostic instead of a wrong-width load.
pub(in crate::hir_codegen) fn safe_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    index: u32,
    origin: TypeId,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // The field stored in the struct has type `inner` where
    // `result_ty == Nullable(inner)` (or result_ty itself if inner
    // was already Nullable and sema preserved it).
    let inner_hir = match result_ty {
        HirType::Nullable(inner) => inner.as_ref(),
        other => other,
    };
    let inner_llvm = cg.type_mapper.map(inner_hir)?;
    if !inner_llvm.is_pointer_type() {
        return Err(crate::error::unsupported(msg::safe_field_non_pointer(
            inner_llvm,
        )));
    }

    let st = cg
        .type_mapper
        .user_type(origin.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(origin)))?;
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = match recv_val {
        BasicValueEnum::PointerValue(p) => p,
        _ => {
            return Err(internal_err(
                crate::error::msg::safe_field_receiver_not_pointer(recv_val.get_type()),
            ));
        }
    };

    let result_llvm = cg.type_mapper.map(result_ty)?;
    let slot = cg.build_entry_alloca(result_llvm, labels::LL_SAFE_SLOT)?;
    // Null-initialise the slot so the null branch is a no-op.
    cg.builder.build_store(slot, cg.zero_of(result_llvm))?;

    let function = cg.current_function()?;
    let null_bb = cg
        .context
        .append_basic_block(function, labels::LL_SAFE_NULL);
    let load_bb = cg
        .context
        .append_basic_block(function, labels::LL_SAFE_LOAD);
    let merge_bb = cg
        .context
        .append_basic_block(function, labels::LL_SAFE_MERGE);

    let is_null = cg.builder.build_is_null(recv_ptr, labels::LL_SAFE_ISNULL)?;
    cg.builder
        .build_conditional_branch(is_null, null_bb, load_bb)?;

    // Null branch — slot stays at its zero/null init; fall through.
    cg.builder.position_at_end(null_bb);
    cg.builder.build_unconditional_branch(merge_bb)?;

    // Load branch — GEP into the struct layout, load the field with
    // its *inner* LLVM type, and store it into the slot. The slot is
    // pointer-shaped (Nullable<T> == ptr); the field is also
    // pointer-shaped (checked above), so they share a layout.
    cg.builder.position_at_end(load_bb);
    let gep = cg
        .builder
        .build_struct_gep(st, recv_ptr, index, &labels::ll_field_gep(index))?;
    let loaded = cg
        .builder
        .build_load(inner_llvm, gep, labels::LL_FIELD_LOAD)?;
    cg.builder.build_store(slot, loaded)?;
    cg.builder.build_unconditional_branch(merge_bb)?;

    // Merge — reload the slot as the Nullable result.
    cg.builder.position_at_end(merge_bb);
    cg.builder
        .build_load(result_llvm, slot, labels::LL_SAFE_VAL)
        .map_err(Into::into)
}
