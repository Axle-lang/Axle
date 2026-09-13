//! `[a, b, c]` literal lowering.
//!
//! Two shapes, decided on the lowered values rather than on the HIR: a
//! literal whose elements all lower to LLVM constants **is** an LLVM
//! constant array and needs no storage at all; anything else is built in
//! an alloca, slot by slot, and loaded back as the aggregate value.

use axle_common::IntBits;
use axle_hir::{HirExpr, HirType};

use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{ElemGep, Value};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{array_storage, ProgramCodegen};
use crate::labels;

/// Lower an `[a, b, c]` array literal to its `[N x T]` aggregate value.
/// `Bool` elements widen to their `i8` storage shape first.
///
/// When every element folds to an LLVM constant the whole literal is one —
/// no alloca, no per-slot store, no load-back. `let c : i32[16] = i32[16];`
/// is the common case: sema expands the default initialiser to sixteen zero
/// literals, and the unrolled form spent 16 GEPs, 16 stores, an aggregate
/// load and an aggregate store on a value spelled `zeroinitializer`.
///
/// The test is on the **lowered values**, not on the HIR: codegen reads
/// only what it just built, so there is no fact here for sema to stamp and
/// none to drift from (CONV-001). Elements are lowered in source order
/// either way, so a literal that turns out non-constant has evaluated its
/// side effects in the same order the slot-by-slot form would have.
pub(in crate::hir_codegen) fn array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;
    let arr_ty =
        downcast::expect_array_type(llvm_ty, "an array literal lowers to an [N x T] array")?;
    // Sema derives an `[a, b, c]` literal's `Static(N)` from its element
    // count, so `array_ty`'s stamped `N` equals `elements.len()`. The store
    // loop below does not rest on that equality: it discharges each index
    // against the stamped `N` itself, in every build profile.
    let slots = u64::from(arr_ty.len());
    let elem_hir = array_ty.array_element();

    let mut values = Vec::with_capacity(elements.len());
    for e in elements {
        let v_raw = cg.lower_expr(e)?;
        values.push(match elem_hir {
            Some(et) => array_storage::widen_to_storage(cg, v_raw, et)?,
            None => v_raw,
        });
    }

    // A literal whose every element is already a constant is one constant, and
    // needs no storage at all. The fold is an optimisation rather than a
    // correctness gate, so a refusal falls through to the alloca below.
    if let Some(folded) = cg.ir().const_array(arr_ty.element(), &values) {
        return Ok(folded.into());
    }

    let alloca = cg.entry_slot(llvm_ty, labels::LL_ARRAY_ALLOCA)?;
    let i32_ty = cg.types().int(IntBits::B32);
    for (i, v) in values.into_iter().enumerate() {
        let idx_i = cg.ir().const_exact(i32_ty, i as i128)?;
        // `slots` is the stamped `[N x T]`'s own length, so the index is
        // discharged against the type the alloca actually has rather than
        // against the count it was built from.
        let inside = InBounds::from_const_bound(idx_i, slots).ok_or_else(|| {
            internal_err(msg::literal_slot_not_in_its_own_buffer(i, slots as usize))
        })?;
        let gep = cg.ir().element_addr(
            ElemGep::Inline(arr_ty),
            alloca.ptr(),
            idx_i,
            IndexProof::Bounded(inside),
            &labels::ll_array_elem(i),
        )?;
        cg.ir().store_at(gep, v)?;
    }
    cg.ir()
        .load_at(alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}
