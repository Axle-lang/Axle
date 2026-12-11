//! `JoinCreate` lowering — `Async::all(futures)` / `await all futures`'s
//! mint half.
//!
//! Registers a real `Future<T[]>` handle by synthesising a per-call-site
//! "join-resume" function (like the spawn thunk) and registering it with
//! `axle_coro_create`. The handle is a genuine `TaskEntry::Coro` entry, so
//! `await`, `.timeout(ms)` and the readiness guard consume it unmodified and
//! no consume-side HIR node exists.
//!
//! This file owns the entry lowering and the frame; the resume function (a
//! suspending state machine) is [`super::join_resume::build_join_resume`].

use axle_common::abi::{symbol, ASYNC_DROP_NONE, ASYNC_STATE_START};
use axle_common::IntBits;
use axle_hir::{AsyncDropKind, HirJoinCreate};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Pointer, Value};
use axle_codegen_llvm_kernel::types::{Packing, StructRepr};

use super::drop_table::{self, DropEntry, SlotRelease};
use super::join_resume::build_join_resume;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::dtor;
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The join frame's slots, by index into [`join_frame_type`].
///
/// The frame is codegen's own (no HIR frame type, unlike an `async fn`'s
/// `__AsyncFrame$f`), so each slot index is named here once.
#[derive(Clone, Copy)]
pub(super) enum JoinFrameField {
    /// The coroutine state word every resume function starts with.
    State,
    /// The runtime collector, which owns everything the join holds.
    Collector,
}

impl JoinFrameField {
    /// The slot's index in the frame struct.
    pub(super) fn index(self) -> u32 {
        match self {
            Self::State => 0,
            Self::Collector => 1,
        }
    }
}

/// Lower `HirExprKind::JoinCreate` — evaluate the futures buffer, hand it to a
/// fresh runtime collector, synthesise (one per call site) the join-resume
/// function, and register a `{ state, collector }` frame via
/// `axle_coro_create` exactly like any other async call.
pub(in crate::hir_codegen) fn join_create<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    jc: &HirJoinCreate,
) -> Result<Value<'ctx>, CodegenError> {
    let futures_val = cg.lower_expr(&jc.futures)?;
    let futures_ptr = futures_val.expect_pointer(msg::JOINCREATE_FUTURES)?;
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();

    // Runtime element count off the futures buffer's `[cap|length]` header —
    // mirrors `array_concat`'s spread-length read (`ARRAY_LEN_OFFSET`).
    let len_gep = cg
        .ir()
        .array_len_field(futures_ptr, labels::LL_JOIN_LEN_GEP)?;
    let count = cg.ir().load_int_at(len_gep, labels::LL_JOIN_LEN_LOAD)?;

    // The collector takes the buffer and the element's release: from here on
    // the join owns both, whichever way it ends.
    let elem_drop = jc.elem_drop;
    let elem_kind = cg
        .ir()
        .const_i64(AsyncDropKind::abi_discriminant_of(elem_drop));
    let elem_dtor = dtor::fn_ptr_or_null(cg, elem_drop.and_then(AsyncDropKind::class), ptr_ty)?;
    let begin_fn = cg.declare_runtime(symbol::JOIN_BEGIN)?;
    let begin_site = cg.ir().call(
        begin_fn,
        &CallArgs::new()
            .and(futures_ptr)
            .and(count)
            .and(elem_kind)
            .and(elem_dtor),
        labels::LL_JOIN_BEGIN_CALL,
    )?;
    let collector = returned::of_call::<Pointer>(begin_site, symbol::JOIN_BEGIN)?;

    // One join-resume function per call site: it alone knows `T`, so the
    // narrow-and-rebuild loop lives there rather than in the type-erased
    // runtime collector. Built under a state of its own: its runtime calls
    // would otherwise sync this frame's arena cursor slot from another function.
    let resume_fn = cg.emit_under_fresh_state(|cg| build_join_resume(cg, &jc.elem_result))?;

    // No `__pend` slots: the join's own suspension is expressed by leaving
    // `state` at `START` and parking on a child (the step records the dep),
    // and its cross-resume progress lives in the collector.
    let frame_ty = join_frame_type(cg);
    let frame_size = cg
        .ir()
        .type_size_i64(frame_ty, labels::LL_JOIN_FRAME_SIZE)
        .map_err(|_| internal_err(msg::JOIN_FRAME_NO_SIZE))?;
    let frame_ptr = alloc_raw_struct(cg, frame_size, labels::LL_JOIN_FRAME_ALLOC)?;
    let state_gep = cg.ir().struct_gep(
        frame_ty,
        frame_ptr,
        JoinFrameField::State.index(),
        labels::LL_JOIN_STATE_GEP,
    )?;
    cg.ir().store_at(
        state_gep,
        cg.ir().const_exact(i64_ty, i128::from(ASYNC_STATE_START))?,
    )?;
    let collector_gep = cg.ir().struct_gep(
        frame_ty,
        frame_ptr,
        JoinFrameField::Collector.index(),
        labels::LL_JOIN_COLLECTOR_GEP,
    )?;
    cg.ir().store_at(collector_gep, collector)?;

    // The collector is the one owned slot, for a `.timeout` cancel before a
    // terminal step; the boxed `Array` result has no release, hence `(NONE, null)`.
    let (drops_ptr, drops_len) = drop_table::define(
        cg,
        labels::LL_JOIN_FRAME_DROPS,
        frame_ty,
        &[DropEntry {
            field: JoinFrameField::Collector.index(),
            release: SlotRelease::JoinCollector,
        }],
    )?;
    let create_fn = cg.declare_runtime(symbol::CORO_CREATE)?;
    let call = cg.ir().call(
        create_fn,
        &CallArgs::new()
            .and(resume_fn.address())
            .and(frame_ptr)
            .and(frame_size)
            .and(drops_ptr)
            .and(drops_len)
            .and(cg.ir().const_i64(ASYNC_DROP_NONE))
            .and(ptr_ty.const_null()),
        labels::LL_JOIN_CREATE_CALL,
    )?;
    cg.call_basic_value(
        call,
        msg::runtime_basic_call_returned_void(symbol::CORO_CREATE),
    )
}

/// The `{ i64 state, ptr collector }` frame layout, indexed by
/// [`JoinFrameField`]. Shared with [`super::join_resume`].
pub(super) fn join_frame_type<'ctx>(cg: &ProgramCodegen<'ctx, '_>) -> StructRepr<'ctx> {
    let i64_ty = cg.types().int(IntBits::B64);
    let ptr_ty = cg.pointer_type();
    cg.types()
        .struct_of(&[i64_ty.into(), ptr_ty.into()], Packing::Padded)
}
