//! Per-block-CSE struct-field GEP builder, shared by `obj.field`
//! reads and the `obj.field = …` lvalue write path so repeated and
//! matched read+write field accesses collapse to a single
//! `getelementptr`.

use inkwell::types::StructType;
use inkwell::values::PointerValue;

use axle_codegen_kernel::ir::Addr;
use axle_codegen_kernel::support::{LlvmTypeIdentity, SsaIdentity};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::{GepCacheKey, GepIndex};
use crate::hir_codegen::ProgramCodegen;

/// Build (or reuse) the struct-field GEP for `(recv_ptr, struct_ty, index)`.
/// Routes through the per-block GEP CSE cache so repeated
/// `obj.field` reads — and matched read+write pairs like
/// `obj.x = obj.x + 1` — collapse to a single `getelementptr`.
///
/// The cache key is `(recv_ptr SSA identity, field index, struct
/// LLVM type)`; the cosmetic IR label is contributed by the caller
/// since read sites use `field.gep` and the lvalue write sites use
/// `lv.field`. Cache hits ignore the label entirely (LLVM doesn't
/// preserve it across SSA reuse anyway).
pub(in crate::hir_codegen) fn cached_struct_field_gep<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    struct_ty: StructType<'ctx>,
    recv_ptr: PointerValue<'ctx>,
    index: u32,
    label: &str,
) -> Result<Addr<'ctx>, CodegenError> {
    // What the field holds, asked of the struct once. The identity shortcut
    // below returns the receiver's own pointer, and *that* is where the answer
    // earns its keep: the address then reports the field's type rather than the
    // struct's, so a store through it is measured against the right one.
    let holds = struct_ty
        .get_field_type_at_index(index)
        .ok_or_else(|| internal_err(msg::safe_field_unknown_field(struct_ty.get_name(), index)))?;
    let key = GepCacheKey {
        base: recv_ptr.ssa_id(),
        index: GepIndex::Field(index),
        elem_ty: struct_ty.llvm_type_id(),
        two_index: false,
        // A field GEP is never a prefetch address.
        hint: false,
    };
    if let Some(cached) = cg.cached_gep(key) {
        return Ok(Addr::assume(cached, holds));
    }
    // Field 0 lives at offset 0 by definition (no struct prologue in
    // LLVM), so `getelementptr %S, ptr %p, i32 0, i32 0` is exactly
    // `%p`. Skipping the GEP keeps the IR slim and lets later passes
    // CSE field-0 reads against the receiver directly. Cache the
    // identity mapping so repeated calls stay O(1).
    if index == 0 {
        cg.record_gep(key, recv_ptr);
        return Ok(Addr::assume(recv_ptr, holds));
    }
    let addr = cg.ir().struct_gep(struct_ty, recv_ptr, index, label)?;
    cg.record_gep(key, addr.ptr());
    Ok(addr)
}
