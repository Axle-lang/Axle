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
//! buffers live. Exit: the builder sits in the walk's exit block, the
//! destination buffer filled.

use crate::error::CodegenError;
use crate::hir_codegen::array_storage::widen_to_storage;
use crate::hir_codegen::concurrency::await_op::narrow_i64_to_hir_type;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, ElemGep};
use axle_hir::HirType;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{FunctionValue, IntValue, PointerValue};
use inkwell::IntPredicate;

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
    resume: FunctionValue<'ctx>,
    walk: NarrowWalk<'ctx, '_>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();

    // A raw kernel entry-alloca (not `cg.build_entry_alloca`): the latter
    // registers a matching `llvm.lifetime.end` against the *outer* function's
    // normal exit chain (`EmitState`'s tracking), which this synthesised,
    // separately-terminated join-resume function does not have — that mismatch
    // is a cross-function instruction reference LLVM rejects at verification.
    let j_slot = cg
        .ir()
        .alloca_in_entry(i64_ty, labels::LL_JOIN_RESUME_J_SLOT)?;
    cg.ir().store(j_slot, i64_ty.const_zero())?;

    let cond_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_COND_BB);
    let body_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_BODY_BB);
    let exit_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_EXIT_BB);
    cg.ir().br(cond_bb)?;

    cg.ir().position(cond_bb);
    let jv = expect_int(
        cg.ir().load(i64_ty, j_slot, labels::LL_JOIN_RESUME_JV)?,
        "join narrow counter is i64",
    )?;
    let in_range = cg.ir().int_compare(
        IntPredicate::ULT,
        jv,
        walk.count,
        labels::LL_JOIN_RESUME_IN_RANGE,
    )?;
    cg.ir().cond_br(in_range, body_bb, exit_bb)?;

    cg.ir().position(body_bb);
    // SAFETY: `jv` is bounded by the `ULT jv, count` guard above; `walk.raw`
    // is the element-0 pointer of a fresh `i64[count]` buffer built by
    // `axle_join_take_raw`.
    let raw_gep = unsafe {
        cg.ir().element_gep(
            ElemGep::Flat(i64_ty.into()),
            walk.raw,
            jv,
            labels::LL_JOIN_RESUME_RAW_GEP,
        )?
    };
    let raw_elem = expect_int(
        cg.ir()
            .load(i64_ty, raw_gep, labels::LL_JOIN_RESUME_RAW_ELEM)?,
        "raw joined child result is i64",
    )?;
    let narrowed = narrow_i64_to_hir_type(cg, raw_elem, walk.elem)?;
    let storage_v = widen_to_storage(cg, narrowed, walk.elem)?;

    // SAFETY: `jv` is bounded by the same guard; `walk.dst` is the element-0
    // pointer of the freshly allocated `T[count]` buffer.
    let dst_gep = unsafe {
        cg.ir().element_gep(
            ElemGep::Flat(walk.elem_storage),
            walk.dst,
            jv,
            labels::LL_JOIN_RESUME_DST_GEP,
        )?
    };
    cg.ir().store(dst_gep, storage_v)?;

    let next = cg.ir().int_add(
        jv,
        i64_ty.const_int(1, false),
        labels::LL_JOIN_RESUME_J_NEXT,
    )?;
    cg.ir().store(j_slot, next)?;
    cg.ir().br(cond_bb)?;

    cg.ir().position(exit_bb);
    Ok(())
}
