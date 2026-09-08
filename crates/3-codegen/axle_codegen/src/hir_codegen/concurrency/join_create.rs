//! `JoinCreate` lowering — `Async::all(futures)` / `await all futures`'s
//! mint half.
//!
//! Registers a real `Future<T[]>` handle — storable, passable, awaitable
//! later exactly like any other coroutine handle — by synthesising a small
//! "join-resume" function (one per call site, the same per-call-site
//! synthesis precedent as the spawn thunk, `thunk::build_thunk`) and
//! registering it with `axle_coro_create`, exactly as an ordinary async-fn
//! call would. **No new consume-side HIR node exists**: `await` /
//! `.timeout(ms)` / the machine re-entry guard (`FutureIsDone`) all already
//! work on this handle unmodified, because it is a genuine `TaskEntry::Coro`
//! entry in the shared handle space.
//!
//! This file owns the entry lowering + the ad-hoc frame; the resume function
//! it registers (a suspending state machine, not a blocking drive) is
//! synthesised by [`super::join_resume::build_join_resume`].

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::header_slot;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_common::abi::{symbol, ASYNC_STATE_START};
use axle_common::limits::ARRAY_LEN_OFFSET;
use axle_hir::HirJoinCreate;
use inkwell::values::BasicValueEnum;
use inkwell::AddressSpace;

use super::join_resume::build_join_resume;
use inkwell::types::StructType;

/// Lower `HirExprKind::JoinCreate` — evaluate the futures buffer, read its
/// runtime length, synthesise (one per call site) the join-resume function,
/// build its frame with a null join-state pointer, and register it via
/// `axle_coro_create` exactly like any other async call.
pub(in crate::hir_codegen) fn join_create<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    jc: &HirJoinCreate,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let futures_val = cg.lower_expr(&jc.futures)?;
    let futures_ptr = futures_val.expect_pointer("JoinCreate.futures")?;
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    // Runtime element count off the futures buffer's `[cap|length]` header —
    // mirrors `array_concat`'s spread-length read (`ARRAY_LEN_OFFSET`).
    let len_gep = header_slot(
        cg,
        futures_ptr,
        axle_common::limits::ARRAY_HEADER_SIZE,
        ARRAY_LEN_OFFSET,
        labels::LL_JOIN_LEN_GEP,
    )?;
    let count = expect_int(
        cg.ir().load_at(len_gep, labels::LL_JOIN_LEN_GEP)?,
        "dynamic array length loads as an i64",
    )?;

    // One join-resume function per call site: it alone knows `T`
    // (`jc.elem_result`), so the narrow-and-rebuild loop lives there rather
    // than in the type-erased runtime collector.
    let resume_fn = build_join_resume(cg, &jc.elem_result)?;

    // Frame `{ state, children_ptr, count, join_state_ptr }`: no `__pend`
    // slots — the join's own suspension is expressed by leaving `state` at
    // `START` and parking on a child (the step records the dep), and its
    // cross-resume progress lives in the runtime collector `join_state_ptr`
    // points at (null until the first step allocates it).
    let frame_ty = join_frame_type(cg);
    let frame_size = frame_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::JOIN_FRAME_NO_SIZE))?;
    let frame_ptr = alloc_raw_struct(cg, frame_size, labels::LL_JOIN_FRAME_ALLOC)?;
    let state_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 0, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store(
        state_gep,
        cg.ir().const_exact(i64_ty, i128::from(ASYNC_STATE_START))?,
    )?;
    let children_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 1, labels::LL_JOIN_CHILDREN_GEP)?;
    cg.ir().store(children_gep, futures_ptr)?;
    let count_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 2, labels::LL_JOIN_COUNT_GEP)?;
    cg.ir().store(count_gep, count)?;
    let js_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 3, labels::LL_JOIN_JS_GEP)?;
    cg.ir().store(js_gep, ptr_ty.const_null())?;

    let create_ty = i64_ty.fn_type(
        &[
            ptr_ty.into(),
            ptr_ty.into(),
            i64_ty.into(),
            ptr_ty.into(),
            i64_ty.into(),
            i64_ty.into(),
            ptr_ty.into(),
        ],
        false,
    );
    let create_fn = cg.declare_runtime_fn(symbol::CORO_CREATE, create_ty)?;
    let resume_ptr = resume_fn.as_global_value().as_pointer_value();
    let call = cg.ir().call(
        create_fn,
        &[
            resume_ptr.into(),
            frame_ptr.into(),
            frame_size.into(),
            ptr_ty.const_null().into(),
            i64_ty.const_zero().into(),
            // `result_kind`: `ASYNC_RESULT_DROP_NONE` — the join's result is
            // a boxed `Array`, not yet a classified release shape (never a
            // raw `AxleString` pointer, so never `ASYNC_RESULT_DROP_STRING`
            // either); `result_dtor`: null (unused by `NONE`).
            i64_ty.const_zero().into(),
            ptr_ty.const_null().into(),
        ],
        labels::LL_JOIN_CREATE_CALL,
    )?;
    cg.call_basic_value(call, "axle_coro_create must return an i64")
}

/// The ad-hoc `{ i64 state, ptr children, i64 count, ptr join_state }` frame
/// layout — self-contained to codegen (no HIR-registered frame type, unlike a
/// real `async fn`'s synthesised `__AsyncFrame$f`), mirroring how
/// `SpawnArgsLayout` builds its packed struct type on the fly. Shared with
/// [`super::join_resume`], which reads the same four fields.
pub(super) fn join_frame_type<'ctx>(cg: &ProgramCodegen<'ctx, '_>) -> StructType<'ctx> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    cg.context.struct_type(
        &[i64_ty.into(), ptr_ty.into(), i64_ty.into(), ptr_ty.into()],
        false,
    )
}
