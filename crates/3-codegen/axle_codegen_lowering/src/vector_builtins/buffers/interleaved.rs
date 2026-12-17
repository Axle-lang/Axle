//! `LoadInterleaved` — one member of each of `lanes` consecutive records.
//!
//! The index is the element the first record starts at. The records are read
//! whole, in one `<stride * lanes x T>` load that the loop vectoriser and the
//! target both recognise as an interleaved access, and the kernel's
//! de-interleaving door keeps the one element of each record the call names:
//!
//! ```text
//!   buf: r0.0 r0.1 r0.2 │ r1.0 r1.1 r1.2 │ r2.0 …      stride 3, member 1
//!        └──────────── one wide load ────────────┘
//!   result: r0.1  r1.1  r2.1  …                         shufflevector, mask 1 4 7 …
//! ```
//!
//! Unchecked, like `load`: the loop that mints the op restates the scalar
//! guards once, up front, against the last record it reads. The load is the
//! element's alignment and alias class, for the reason `load` is
//! (`memory`'s module `//!`).

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::Value;

use super::memory::settle_lane_access;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::{compute_index_gep, GepPlan, IndexAccess};
use crate::vector_builtins::{vec_llvm_ty, LaneBuffer, ProgramCodegen};

/// The element of its record an interleaved load keeps.
#[derive(Debug, Clone, Copy)]
pub(in crate::vector_builtins) struct RecordMember {
    /// Elements in one record.
    pub stride: u32,
    /// Which element of the record the lanes take.
    pub member: u32,
}

/// `loadInterleaved(buf, i)` — args `[buf, i]`, `shape` the result's lanes.
pub(in crate::vector_builtins) fn lower_load_interleaved<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    record: RecordMember,
    args: &[HirExpr],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    let [buf, idx] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };

    let RecordMember { stride, member } = record;
    if stride < 2 || member >= stride {
        return Err(internal_err(msg::INTERLEAVED_MEMBER_OUTSIDE_RECORD));
    }

    let wide_lanes = shape
        .lanes
        .checked_mul(stride)
        .ok_or_else(|| internal_err(msg::INTERLEAVED_RECORDS_TOO_WIDE))?;
    let wide = VectorShape::new(shape.elem, wide_lanes);

    let access = IndexAccess::unguarded(buf, idx, buffer.len_source);
    let plan = GepPlan::read(labels::LL_VEC_GEP, labels::LL_VEC_GEP);

    // The bare pointer, and the wide type restated on purpose: `stride * lanes`
    // elements are read through an address that describes one.
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let wide_ty = vec_llvm_ty(cg, wide)?;
    let records = cg
        .ir()
        .load(wide_ty, gep, labels::LL_VEC_LOAD_INTERLEAVED)?;
    let inst = records
        .instruction()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    settle_lane_access(cg, wide, inst, buffer.bytes)?;

    let kept = cg
        .ir()
        .deinterleave(records, stride, member, labels::LL_VEC_DEINTERLEAVE)?;
    if kept.repr() != vec_llvm_ty(cg, shape)? {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }

    Ok(kept.into())
}

#[cfg(test)]
mod tests;
