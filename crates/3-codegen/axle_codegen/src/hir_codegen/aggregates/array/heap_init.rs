//! `[a, b, c]` literal **targeting a dynamic `T[]` slot** (HIR
//! `HeapArrayInit`) — a heap buffer carrying the `[ capacity | length ]`
//! header, filled by one block copy from a read-only global when every element
//! is a constant, slot by slot otherwise.
//!
//! Entry invariant: `array_ty` is `Array { size: Dynamic, elem }` (stamped by
//! `axle_sema::hir_builder::expr::mem::collections`), and every element type is
//! one with no per-slot cleanup (sema restricts the heap literal to those), so
//! the buffer is fully written by the fill below and the scope-exit
//! `DropArray` releases it with `libc::free` reading the length header.

use axle_common::IntBits;
use axle_hir::{HirAllocStrategy, HirExpr, HirType};

use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::ir::{Array, ElemGep, Pointer, Value};
use axle_codegen_kernel::module;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates::array::{elem_alignment, elem_size_bytes};
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::{array_storage, mem, ProgramCodegen};
use crate::labels;

/// Lower a `HeapArrayInit`. Allocates a header-bearing heap buffer
/// (`malloc_array_core`, count = element count, no runtime guard — the count is
/// a compile-time constant, zero for a `T[]`-targeted `[]`) and fills it,
/// returning the user pointer
/// (past the header) so bounds-checked indexing and the scope-exit free read
/// the `[ capacity | length ]` header exactly like a `malloc<T>(n)` buffer.
pub(in crate::hir_codegen) fn heap_array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    strategy: HirAllocStrategy,
    array_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let elem_hir = array_ty
        .array_element()
        .ok_or_else(|| internal_err(msg::index_receiver_not_indexable(array_ty)))?
        .clone();
    let i64_ty = cg.types().int(IntBits::B64);
    let slots = elements.len() as u64;
    let count = cg.ir().const_exact(i64_ty, i128::from(slots))?;
    let buffer = mem::malloc_array_core(cg, &elem_hir, count, strategy, false)?;
    let buffer_ptr = buffer.expect_pointer("heap_array_init")?;
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(&elem_hir)?;

    // Every element is lowered before any of them is stored, so the copy below
    // can be weighed against the run as a whole. The order the elements are
    // evaluated in is unchanged, and the allocation still precedes all of them.
    let mut values = Vec::with_capacity(elements.len());
    for e in elements {
        let v_raw = cg.lower_expr(e)?;
        values.push(array_storage::widen_to_storage(cg, v_raw, &elem_hir)?);
    }

    // An empty `[]` has no run to copy, and a `[0 x T]` global would be one.
    if let Some(folded) = (slots > 0)
        .then(|| cg.ir().const_array(elem_storage_ty, &values))
        .flatten()
    {
        if let Some(byte_len) = elem_size_bytes(cg, &elem_hir).and_then(|s| s.checked_mul(slots)) {
            fill_from_constant_run(cg, buffer_ptr, folded, &elem_hir, byte_len)?;
            return Ok(buffer);
        }
    }

    for (i, v) in values.into_iter().enumerate() {
        let idx = cg.ir().const_exact(i64_ty, i as i128)?;
        // The buffer holds exactly `slots` elements and `i` runs below it, so
        // the in-bounds claim is one the kernel *checks* rather than one this
        // site asserts: `from_const_bound` reads the constant index and the
        // constant length and refuses the pair it cannot discharge.
        let inside = InBounds::from_const_bound(idx, slots).ok_or_else(|| {
            internal_err(msg::literal_slot_not_in_its_own_buffer(i, elements.len()))
        })?;
        let slot = cg.ir().element_addr(
            ElemGep::Flat(elem_storage_ty),
            buffer_ptr,
            idx,
            IndexProof::Bounded(inside),
            &labels::ll_array_elem(i),
        )?;
        cg.ir().store_at(slot, v)?;
    }
    Ok(buffer)
}

/// Fill a freshly allocated buffer from a read-only global holding the run's
/// bytes.
///
/// A literal whose every element is already a constant **is** one `[N x T]`
/// value, so its contents are a block copy rather than one GEP and one store per
/// element: `[0, 0, 2, 0x7d]` spelled in the source stops costing an unrolled
/// run of address computations in every caller of the function that builds it.
///
/// The global goes through [`module::define_content_addressed`] rather than
/// `declare_global`, which is what gives it `constant`, `private` and
/// `unnamed_addr` together — `unnamed_addr` being the one that lets the linker
/// fold two runs of equal bytes.
///
/// Refusing is always safe: an element kind the kernel will not fold into a
/// constant array, or a composite element whose extent is not a literal here,
/// leaves the caller to store slot by slot.
fn fill_from_constant_run<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    buffer_ptr: Pointer<'ctx>,
    folded: Array<'ctx>,
    elem_hir: &HirType,
    byte_len: u64,
) -> Result<(), CodegenError> {
    let align = elem_alignment(cg, elem_hir)?;
    cg.mcg.const_array_counter += 1;
    let name = labels::ll_const_array_global(cg.mcg.const_array_counter);
    let global = module::define_content_addressed(&cg.mcg.module, &name, folded.into());
    global.set_alignment(align);
    let size = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B64), i128::from(byte_len))?;
    cg.memcpy_buffer(
        buffer_ptr,
        align.bytes(),
        global.address(),
        align.bytes(),
        size,
    )
}
