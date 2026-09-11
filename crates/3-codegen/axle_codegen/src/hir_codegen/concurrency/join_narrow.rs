//! The join-resume machine's result-conversion walk.
//!
//! `axle_join_take_raw` hands back an `i64[count]` scratch buffer — every
//! child result boxed through the uniform 64-bit coroutine slot. Turning that
//! into the `T[]` the program asked for is a per-element narrowing only
//! codegen can perform, because only codegen knows `T` (CONV-001).
//!
//! Split from [`super::join_resume`], which owns the state machine: this is
//! the one phase that is about converting values rather than about which state
//! the machine is in.
//!
//! Entry: the builder positioned wherever the caller left it, with both
//! buffers live — the loop's blocks are appended to whatever function that
//! position names, so the caller does not have to say which. Exit: the
//! builder sits in the walk's exit block, the destination buffer filled.

use inkwell::types::BasicTypeEnum;
use inkwell::values::{IntValue, PointerValue};

use axle_codegen_kernel::bounds::{InBounds, IndexProof};
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::ElemGep;
use axle_codegen_kernel::regions::{CountedLoop, CountedLoopLabels};
use axle_hir::HirType;

use crate::error::CodegenError;
use crate::hir_codegen::array_storage::widen_to_storage;
use crate::hir_codegen::concurrency::await_op::narrow_i64_to_hir_type;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The narrowing walk's two buffers and the element type it converts through.
pub(super) struct NarrowWalk<'ctx, 'a> {
    /// The `i64[count]` scratch buffer `axle_join_take_raw` handed over.
    pub(super) raw: PointerValue<'ctx>,
    /// The freshly allocated `T[count]` the walk fills.
    pub(super) dst: PointerValue<'ctx>,
    /// How many children settled.
    pub(super) count: IntValue<'ctx>,
    /// `T` — only codegen knows it (CONV-001).
    pub(super) elem: &'a HirType,
    /// `T`'s storage-shaped LLVM type, which the destination GEP strides by.
    pub(super) elem_storage: BasicTypeEnum<'ctx>,
}

/// Walk the raw `i64[count]` buffer, narrowing each element to `T` and storing
/// it into the fresh `T[count]`. Leaves the builder in the loop's exit block.
pub(super) fn narrow_children_into<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    walk: NarrowWalk<'ctx, '_>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();

    // A raw kernel entry-alloca (not `cg.entry_slot`): the latter
    // registers a matching `llvm.lifetime.end` against the *outer* function's
    // normal exit chain (`EmitState`'s tracking), which this synthesised,
    // separately-terminated join-resume function does not have — that mismatch
    // is a cross-function instruction reference LLVM rejects at verification.
    let j_slot = cg
        .ir()
        .slot_in_entry(i64_ty, labels::LL_JOIN_RESUME_J_SLOT)?;

    let loop_ = CountedLoop::open(
        &cg.ir(),
        j_slot,
        walk.count,
        // The count is how many children settled — never negative.
        Signedness::Unsigned,
        CountedLoopLabels {
            header: labels::LL_JOIN_RESUME_COND_BB,
            body: labels::LL_JOIN_RESUME_BODY_BB,
            latch: labels::LL_JOIN_RESUME_LATCH,
            exit: labels::LL_JOIN_RESUME_EXIT_BB,
            iv: labels::LL_JOIN_RESUME_JV,
            compare: labels::LL_JOIN_RESUME_IN_RANGE,
            next: labels::LL_JOIN_RESUME_J_NEXT,
        },
    )?;
    let jv = loop_.iv();

    let in_raw = InBounds::assume_static(
        jv,
        "the counted loop's own header keeps the induction variable in 0..count, the length of \
         the i64 buffer axle_join_take_raw built",
    );
    let raw_gep = cg.ir().element_addr(
        ElemGep::Flat(i64_ty.into()),
        walk.raw,
        jv,
        IndexProof::Bounded(in_raw),
        labels::LL_JOIN_RESUME_RAW_GEP,
    )?;
    let raw_elem = cg
        .ir()
        .load_int_at(raw_gep, labels::LL_JOIN_RESUME_RAW_ELEM)?;
    let narrowed = narrow_i64_to_hir_type(cg, raw_elem, walk.elem)?;
    let storage_v = widen_to_storage(cg, narrowed, walk.elem)?;

    let in_dst = InBounds::assume_static(
        jv,
        "the same bound, against the freshly allocated destination buffer of the same count",
    );
    let dst_gep = cg.ir().element_addr(
        ElemGep::Flat(walk.elem_storage),
        walk.dst,
        jv,
        IndexProof::Bounded(in_dst),
        labels::LL_JOIN_RESUME_DST_GEP,
    )?;
    cg.ir().store_at(dst_gep, storage_v)?;

    Ok(loop_.close(&cg.ir())?)
}
