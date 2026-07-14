//! `JoinCreate` lowering — `Async::all(futures)` / `await all futures`'s
//! mint half (see `.claude/docs/concurrency/join-all.md`).
//!
//! Registers a real `Future<T[]>` handle — storable, passable, awaitable
//! later exactly like any other coroutine handle — by synthesising a small
//! "join-resume" function (one per call site, the same per-call-site
//! synthesis precedent as the spawn thunk, `thunk::build_thunk`) and
//! registering it with `axle_coro_create`, exactly as an ordinary async-fn
//! call would. **No new consume-side HIR node exists**: `await` /
//! `.timeout(ms)` / the machine re-entry guard (`FutureIsDone`) all already
//! work on this handle unmodified, because it is a genuine `TaskEntry::Coro`
//! entry in the shared handle space — the storable requirement falls out of
//! reusing the existing coroutine machinery rather than inventing a second
//! consume path.
//!
//! The join-resume function's body:
//! 1. reads its two frame fields (the children buffer pointer, the count),
//! 2. calls `axle_join_drive_and_collect` — drives every child handle to
//!    completion inline (round-robin under the hood, so every other
//!    coroutine keeps advancing; the same "holds its native stack frame
//!    while it drives" cost model as an in-`try` await), collecting each
//!    raw (unnarrowed) `i64` result into a header-bearing buffer, or
//!    leaving the first-by-order exception pending and returning null,
//! 3. checks `axle_has_exception()`: if set, stores `__state = DONE` and
//!    returns 0 — the scheduler's own post-resume check
//!    (`coro_scheduler::run_one_round`) captures any pending exception into
//!    this handle's `Done { exception }` before it ever looks at the
//!    returned value or the state word, so no join-specific capture code is
//!    needed;
//! 4. otherwise narrows each raw child result to the stamped element type
//!    `T` (only codegen knows `T` — CONV-001) and rebuilds a genuine `T[]`
//!    via the ordinary dynamic-array allocator, frees the raw buffer and
//!    the (`JoinCreate`-owned) children buffer, boxes the array pointer
//!    through the same composite convention any other coroutine's `Array`
//!    result already uses (`thunk::widen_value_to_i64`), and returns.
//!
//! Because the whole join settles inside one resume invocation (a single
//! blocking drive, not a re-tested peek), the joined handle needs no
//! per-round "is everything done yet" polling at all — an improvement over
//! the join-all spec's original V1 sketch, which anticipated an O(N)
//! re-test every scheduler tour.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::tier_resolver::emit_buffer_free;
use crate::hir_codegen::array_storage::widen_to_storage;
use crate::hir_codegen::concurrency::await_op::narrow_i64_to_hir_type;
use crate::hir_codegen::concurrency::raw_alloc::alloc_raw_struct;
use crate::hir_codegen::concurrency::thunk::widen_value_to_i64;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::mem::{dynamic_array_alloc_base, header_slot, malloc_array_core};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_common::abi::{symbol, ASYNC_STATE_DONE, ASYNC_STATE_START};
use axle_common::limits::ARRAY_LEN_OFFSET;
use axle_hir::{ArraySize, HirAllocStrategy, HirJoinCreate, HirType};
use inkwell::module::Linkage;
use inkwell::values::{BasicValueEnum, FunctionValue};
use inkwell::AddressSpace;
use inkwell::IntPredicate;

/// Lower `HirExprKind::JoinCreate` — evaluate the futures buffer, read its
/// runtime length, synthesise (or would-be-cache, per call site) the
/// join-resume function, build its tiny frame, and register it via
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
    let len_gep = header_slot(cg, futures_ptr, ARRAY_LEN_OFFSET, labels::LL_JOIN_LEN_GEP)?;
    let count = expect_int(
        cg.ir().load(i64_ty, len_gep, labels::LL_JOIN_LEN_GEP)?,
        "dynamic array length loads as an i64",
    )?;

    // One join-resume function per call site: it alone knows `T`
    // (`jc.elem_result`), so the narrow-and-rebuild loop lives here rather
    // than in the type-erased runtime driver.
    let resume_fn = build_join_resume(cg, &jc.elem_result)?;

    // A tiny frame — `{ state, children_ptr, count }` — no `__pend` slots,
    // no locals: the join never suspends its own machine (the resume body
    // drives the loop inline, exactly like an in-`try` await).
    let frame_ty = join_frame_type(cg);
    let frame_size = frame_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::JOIN_FRAME_NO_SIZE))?;
    let frame_ptr = alloc_raw_struct(cg, frame_size, labels::LL_JOIN_FRAME_ALLOC)?;
    let state_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 0, labels::LL_JOIN_STATE_GEP)?;
    cg.ir()
        .store(state_gep, i64_ty.const_int(ASYNC_STATE_START as u64, false))?;
    let children_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 1, labels::LL_JOIN_CHILDREN_GEP)?;
    cg.ir().store(children_gep, futures_ptr)?;
    let count_gep = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 2, labels::LL_JOIN_COUNT_GEP)?;
    cg.ir().store(count_gep, count)?;

    let create_ty = i64_ty.fn_type(
        &[
            ptr_ty.into(),
            ptr_ty.into(),
            i64_ty.into(),
            ptr_ty.into(),
            i64_ty.into(),
            i64_ty.into(),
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
            // `result_owns_string`: false — the join's result is a boxed
            // `Array`, never a raw `AxleString` pointer.
            i64_ty.const_zero().into(),
        ],
        labels::LL_JOIN_CREATE_CALL,
    )?;
    cg.call_basic_value(call, "axle_coro_create must return an i64")
}

/// The ad-hoc `{ i64 state, ptr children, i64 count }` frame layout —
/// self-contained to codegen (no HIR-registered frame type, unlike a real
/// `async fn`'s synthesised `__AsyncFrame$f`), mirroring how
/// `SpawnArgsLayout` builds its packed struct type on the fly.
fn join_frame_type<'ctx>(cg: &ProgramCodegen<'ctx, '_>) -> inkwell::types::StructType<'ctx> {
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    cg.context
        .struct_type(&[i64_ty.into(), ptr_ty.into(), i64_ty.into()], false)
}

/// Synthesise the `internal i64 (*mut u8)` join-resume function for this
/// call site. Mirrors `thunk::build_thunk`'s add-function / append /
/// position dance: builds a wholly separate function, then restores the
/// caller's builder position so the outer lowering resumes undisturbed.
fn build_join_resume<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem_result: &HirType,
) -> Result<FunctionValue<'ctx>, CodegenError> {
    cg.mcg.thunk_counter += 1;
    let name = symbol::join_resume_name(cg.mcg.thunk_counter);
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let frame_ty = join_frame_type(cg);
    let fn_ty = i64_ty.fn_type(&[ptr_ty.into()], false);
    let resume = cg
        .mcg
        .module
        .add_function(&name, fn_ty, Some(Linkage::Internal));

    let saved = cg.ir().insert_block();
    let entry = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_ENTRY);
    cg.ir().position(entry);

    let frame_ptr = expect_ptr(
        resume
            .get_nth_param(0)
            .ok_or_else(|| internal_err(msg::JOIN_RESUME_FRAME_PARAM_MISSING))?,
        "join-resume frame param is a pointer",
    )?;

    let children_gep =
        cg.ir()
            .struct_gep(frame_ty, frame_ptr, 1, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?;
    let children_ptr = expect_ptr(
        cg.ir()
            .load(ptr_ty, children_gep, labels::LL_JOIN_RESUME_CHILDREN_LOAD)?,
        "join frame children field is a pointer",
    )?;
    let count_gep =
        cg.ir()
            .struct_gep(frame_ty, frame_ptr, 2, labels::LL_JOIN_RESUME_COUNT_LOAD)?;
    let count = expect_int(
        cg.ir()
            .load(i64_ty, count_gep, labels::LL_JOIN_RESUME_COUNT_LOAD)?,
        "join frame count field is i64",
    )?;

    let collect_ty = ptr_ty.fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let collect_fn = cg.declare_runtime_fn(symbol::JOIN_DRIVE_AND_COLLECT, collect_ty)?;
    let site = cg.ir().call(
        collect_fn,
        &[children_ptr.into(), count.into()],
        labels::LL_JOIN_RESUME_COLLECT_CALL,
    )?;
    let raw_ptr = expect_ptr(
        cg.call_basic_value(site, "axle_join_drive_and_collect must return a pointer")?,
        "axle_join_drive_and_collect returns a pointer",
    )?;

    // The children (futures) buffer is a codegen-owned fresh copy that
    // `axle_join_drive_and_collect` has now fully consumed (it drove every
    // child). Free it here, before the exception branch, so it is released
    // exactly once on BOTH outcomes: the exception path returns early without
    // reaching the success-path frees below, so freeing it there alone leaked
    // the handle buffer on every join whose child threw.
    let children_base = dynamic_array_alloc_base(cg, children_ptr)?;
    emit_buffer_free(cg, children_base, None)?;

    let has_exc_fn_ty = cg.context.bool_type().fn_type(&[], false);
    let has_exc_fn = cg.declare_runtime_fn(symbol::HAS_EXCEPTION, has_exc_fn_ty)?;
    let has_exc_site = cg
        .ir()
        .call(has_exc_fn, &[], labels::LL_JOIN_RESUME_HAS_EXC)?;
    let has_exc = expect_int(
        cg.call_basic_value(has_exc_site, "axle_has_exception must return an i1")?,
        "axle_has_exception returns an i1",
    )?;

    let exc_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_EXC_BB);
    let ok_bb = cg.ir().append_in(resume, labels::LL_JOIN_RESUME_OK_BB);
    cg.ir().cond_br(has_exc, exc_bb, ok_bb)?;

    // Exception path: the scheduler's post-resume check
    // (`coro_scheduler::run_one_round`) captures ANY exception left pending
    // by this call into this handle's own `Done { exception }` before it
    // ever inspects the returned value or the state word — mirrors any
    // throwing coroutine's completion, no join-specific capture needed.
    cg.ir().position(exc_bb);
    let state_gep_exc = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 0, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store(
        state_gep_exc,
        i64_ty.const_int(ASYNC_STATE_DONE as u64, false),
    )?;
    cg.ir().ret(Some(&i64_ty.const_zero()))?;

    // Success path: narrow each raw child result to `T`, rebuild a real
    // `T[]`, free both scratch buffers, box the array pointer, done.
    cg.ir().position(ok_bb);
    let elem_storage_ty = cg.mcg.type_mapper.array_elem_storage_type(elem_result)?;
    let result_val =
        malloc_array_core(cg, elem_result, count, HirAllocStrategy::LibcMalloc, false)?;
    let result_ptr = result_val.expect_pointer("join result array")?;

    // A raw kernel entry-alloca (not `cg.build_entry_alloca`): the latter
    // registers a matching `llvm.lifetime.end` against the *outer*
    // function's normal exit chain (`EmitState`'s tracking), which this
    // synthesised, separately-terminated join-resume function does not
    // have — that mismatch is a cross-function instruction reference LLVM
    // rejects at verification.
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
        count,
        labels::LL_JOIN_RESUME_IN_RANGE,
    )?;
    cg.ir().cond_br(in_range, body_bb, exit_bb)?;

    cg.ir().position(body_bb);
    // SAFETY: `jv` is bounded by the `ULT jv, count` guard above; `raw_ptr`
    // is the element-0 pointer of a fresh `i64[count]` buffer built by
    // `axle_join_drive_and_collect`.
    let raw_gep = unsafe {
        cg.mcg
            .builder
            .build_gep(i64_ty, raw_ptr, &[jv], labels::LL_JOIN_RESUME_RAW_GEP)?
    };
    let raw_elem = expect_int(
        cg.ir()
            .load(i64_ty, raw_gep, labels::LL_JOIN_RESUME_RAW_ELEM)?,
        "raw joined child result is i64",
    )?;
    let narrowed = narrow_i64_to_hir_type(cg, raw_elem, elem_result)?;
    let storage_v = widen_to_storage(cg, narrowed, elem_result)?;
    // SAFETY: `jv` is bounded by the same guard; `result_ptr` is the
    // element-0 pointer of the freshly allocated `T[count]` buffer.
    let dst_gep = unsafe {
        cg.mcg.builder.build_gep(
            elem_storage_ty,
            result_ptr,
            &[jv],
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
    let raw_base = dynamic_array_alloc_base(cg, raw_ptr)?;
    emit_buffer_free(cg, raw_base, None)?;

    let array_ty = HirType::Array {
        elem: Box::new(elem_result.clone()),
        size: ArraySize::Dynamic,
    };
    let boxed = widen_value_to_i64(cg, Some(result_val), &array_ty)?;
    let state_gep_ok = cg
        .ir()
        .struct_gep(frame_ty, frame_ptr, 0, labels::LL_JOIN_STATE_GEP)?;
    cg.ir().store(
        state_gep_ok,
        i64_ty.const_int(ASYNC_STATE_DONE as u64, false),
    )?;
    cg.ir().ret(Some(&boxed))?;

    if let Some(block) = saved {
        cg.ir().position(block);
    }
    Ok(resume)
}
