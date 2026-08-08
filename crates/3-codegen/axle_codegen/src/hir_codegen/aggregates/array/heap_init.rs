//! `[a, b, c]` literal **targeting a dynamic `T[]` slot** (HIR
//! `HeapArrayInit`) — a heap buffer carrying the `[ capacity | length ]`
//! header, filled slot-by-slot.
//!
//! Entry invariant: `array_ty` is `Array { size: Dynamic, elem }` (stamped by
//! `axle_sema::hir_builder::expr::mem::collections`), and every element type is
//! one with no per-slot cleanup (sema restricts the heap literal to those), so
//! the buffer is fully written by the stores below and the scope-exit
//! `DropArray` releases it with `libc::free` reading the length header.

use axle_codegen_kernel::ElemGep;
use axle_hir::{HirAllocStrategy, HirExpr, HirType};
use inkwell::values::BasicValueEnum;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lower a `HeapArrayInit`. Allocates a header-bearing heap buffer
/// (`malloc_array_core`, count = element count, no runtime guard — the count is
/// a positive compile-time constant) and stores each element into its slot
/// through a flat `T [i]` GEP off the user pointer, returning that user pointer
/// (past the header) so bounds-checked indexing and the scope-exit free read
/// the `[ capacity | length ]` header exactly like a `malloc<T>(n)` buffer.
pub(in crate::hir_codegen) fn heap_array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    strategy: HirAllocStrategy,
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_hir = array_ty
        .array_element()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(array_ty)))?
        .clone();
    let count = cg
        .context
        .i64_type()
        .const_int(elements.len() as u64, false);
    let buffer = crate::hir_codegen::mem::malloc_array_core(cg, &elem_hir, count, strategy, false)?;
    let buffer_ptr = buffer.expect_pointer("heap_array_init")?;
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&elem_hir)?;
    for (i, e) in elements.iter().enumerate() {
        let v_raw = cg.lower_expr(e)?;
        let v = crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, &elem_hir)?;
        let idx = cg.context.i64_type().const_int(i as u64, false);
        // SAFETY: `buffer_ptr` is the user element-0 pointer of a freshly
        // allocated `[count x T]` buffer with `count == elements.len()`, so
        // the flat `[i]` GEP for the constant `i < count` addresses a slot
        // inside that allocation — the `inbounds` obligation `element_gep`
        // carries. The emitted GEP computes an address without dereferencing.
        let gep = unsafe {
            cg.ir().element_gep(
                ElemGep::Flat(elem_storage_ty),
                buffer_ptr,
                idx,
                &labels::ll_array_elem(i),
            )?
        };
        cg.ir().store(gep, v)?;
    }
    Ok(buffer)
}
