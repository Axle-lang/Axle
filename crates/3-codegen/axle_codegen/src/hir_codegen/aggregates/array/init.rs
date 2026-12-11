//! `[a, b, c]` literal lowering.
//!
//! Two shapes, decided on the lowered values: a literal whose elements all lower
//! to LLVM constants **is** a constant array and needs no storage; anything else
//! is built in an alloca slot by slot and loaded back as the aggregate.

use axle_common::IntBits;
use axle_hir::{HirExpr, HirType};

use axle_codegen_llvm_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{ElemGep, Value};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{array_storage, ProgramCodegen};
use crate::labels;

/// Lowers an `[a, b, c]` literal to its `[N x T]` aggregate value; `Bool`
/// elements widen to their `i8` storage shape first.
///
/// When every element folds to an LLVM constant the literal is one: no alloca,
/// store or load-back. `let c : i32[16] = i32[16];` is the common case, sema
/// expanding the default initialiser to zero literals that the unrolled form
/// would spend GEPs and stores on for a `zeroinitializer`.
///
/// The test reads the **lowered values**, which codegen just built, so there is
/// no fact for sema to stamp. Elements lower in source order either way.
pub(in crate::hir_codegen) fn array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;
    let arr_ty =
        downcast::expect_array_type(llvm_ty, "an array literal lowers to an [N x T] array")?;
    // Sema derives `Static(N)` from the element count, but the store loop does
    // not rest on that: it discharges each index against the stamped `N`.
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

    // The fold is an optimisation, not a correctness gate: a refusal falls
    // through to the alloca.
    if let Some(folded) = cg.ir().const_array(arr_ty.element(), &values) {
        return Ok(folded.into());
    }

    let alloca = cg.entry_slot(llvm_ty, labels::LL_ARRAY_ALLOCA)?;
    let i32_ty = cg.types().int(IntBits::B32);
    for (i, v) in values.into_iter().enumerate() {
        let idx_i = cg.ir().const_exact(i32_ty, i as i128)?;
        // Discharged against the alloca's own type, not the count it was built from.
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
