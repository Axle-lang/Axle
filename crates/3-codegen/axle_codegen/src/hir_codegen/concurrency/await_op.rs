//! Handle-consumption lowering: `await` / `.join()` call the
//! verb's runtime entry (`axle_coro_await` for a `Future<T>`,
//! `axle_thread_await` for a `Task<T>`) and narrow the resulting
//! `i64` back to the expression's HIR type. Also hosts the
//! non-consuming `task.isAlive()` peek.
//!
//! Named `await_op` rather than `await` because the latter is a
//! reserved keyword in Rust 2018+ and can't be used as an
//! unescaped module path.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_float, expect_int, Diamond};
use axle_common::abi::symbol;
use axle_hir::{AwaitRuntime, HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::AddressSpace;

/// Extract an `IntValue` from a `BasicValueEnum`, returning
/// `internal_err` if the value is not integer-typed. Concurrency
/// handles are i64 by ABI contract; a non-integer here means sema
/// and codegen drifted.
fn require_int_handle(v: BasicValueEnum<'_>) -> Result<IntValue<'_>, CodegenError> {
    match v {
        BasicValueEnum::IntValue(iv) => Ok(iv),
        _ => Err(internal_err(msg::AWAIT_HANDLE_NOT_INT)),
    }
}

pub(in crate::hir_codegen) fn await_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    runtime: AwaitRuntime,
    result_ty: &HirType,
    node_id: axle_hir::HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = require_int_handle(handle)?;

    // The execution stack is read off the sema-stamped `runtime` field
    // (stamped by sema at HIR construction; codegen never re-inspects the
    // future type — CONV-001).
    let (sym, label) = match runtime {
        AwaitRuntime::Coro => (symbol::CORO_AWAIT, labels::LL_CORO_AWAIT_CALL),
        AwaitRuntime::Thread => (symbol::THREAD_AWAIT, labels::LL_AWAIT_CALL),
    };
    let i64_ty = cg.context.i64_type();
    let await_fn_ty = i64_ty.fn_type(&[i64_ty.into()], false);
    let await_fn = cg.declare_runtime_fn(sym, await_fn_ty)?;

    let site = cg.ir().call(await_fn, &[handle_i64.into()], label)?;
    let raw_i64 = expect_int(
        cg.call_basic_value(site, "the await runtime entry must return an i64")?,
        "await runtime entry returns an i64",
    )?;
    // The consume can surface an exception: a coroutine / offload
    // that finished exceptionally is re-stashed into this thread's
    // slot by the runtime, and the verb itself raises on a
    // consumed / wrong-kind handle. Same post-call poll a may-throw
    // Call gets — without it the throw is silently swallowed. The await
    // node id carries the owned-local cleanup stamp (sema stamps it via
    // `CallIdCollector`) so the unwind edge frees the locals live across
    // the await instead of leaking them.
    let cleanups = crate::hir_codegen::exceptions::cleanups_for_node(cg, node_id);
    crate::hir_codegen::exceptions::emit_post_call_unwind_check(cg, cleanups)?;

    narrow_i64_to_hir_type(cg, raw_i64, result_ty)
}

/// `task.isAlive()` — non-consuming liveness peek. Lowers the task
/// handle and calls `axle_task_is_alive(handle) -> i1`.
pub(in crate::hir_codegen) fn task_is_alive<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    task: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let handle = require_int_handle(cg.lower_expr(task)?)?;
    let bool_ty = cg.context.bool_type();
    let i64_ty = cg.context.i64_type();
    let fn_ty = bool_ty.fn_type(&[i64_ty.into()], false);
    let alive_fn = cg.declare_runtime_fn(symbol::TASK_IS_ALIVE, fn_ty)?;
    let site = cg
        .ir()
        .call(alive_fn, &[handle.into()], labels::LL_TASK_IS_ALIVE)?;
    // Non-throwing by design: `axle_task_is_alive` only reads the task
    // state from the task_table, never raising. No `emit_post_call_unwind_check`
    // is emitted — unlike the consuming `await`/`join` verbs, this peek
    // cannot leave an exception in the thread slot.
    cg.call_basic_value(site, "axle_task_is_alive must return an i1")
}

/// `is_done(handle)` — the machine re-entry guard: a non-driving
/// readiness peek on a Task / Future handle.
pub(in crate::hir_codegen) fn future_is_done<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let handle = require_int_handle(cg.lower_expr(fut)?)?;
    let bool_ty = cg.context.bool_type();
    let i64_ty = cg.context.i64_type();
    let fn_ty = bool_ty.fn_type(&[i64_ty.into()], false);
    let is_done_fn = cg.declare_runtime_fn(symbol::FUTURE_IS_DONE, fn_ty)?;
    let site = cg
        .ir()
        .call(is_done_fn, &[handle.into()], labels::LL_FUTURE_IS_DONE)?;
    // Non-throwing by design: `axle_future_is_done` only reads the
    // readiness flag off the handle without driving the machine, never
    // raising. No `emit_post_call_unwind_check` is emitted — this peek
    // cannot leave an exception in the thread slot.
    cg.call_basic_value(site, "axle_future_is_done must return an i1")
}

/// `fut.timeout(ms)` — drive the event loop until the future resolves
/// (consume + narrow the value) or the deadline hits, in which case the
/// future is cancelled and `TimeoutException` is raised. The consume
/// path is polled for a coroutine throw *before* narrowing — a composite
/// result must not dereference the thunk's null-on-throw box — while the
/// expiry path's raised timeout surfaces through the post-merge poll, so
/// an enclosing `try`/`catch` catches either with no second control
/// channel.
pub(in crate::hir_codegen) fn await_timeout<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    millis: &HirExpr,
    result_ty: &HirType,
    node_id: axle_hir::HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let handle = require_int_handle(cg.lower_expr(fut)?)?;
    let ms_raw = require_int_handle(cg.lower_expr(millis)?)?;
    let i64_ty = cg.context.i64_type();
    let bool_ty = cg.context.bool_type();
    let ms = if ms_raw.get_type().get_bit_width() == 64 {
        ms_raw
    } else {
        cg.ir()
            .int_s_extend(ms_raw, i64_ty, labels::LL_TIMER_MS_SEXT)?
    };
    let wait_ty = bool_ty.fn_type(&[i64_ty.into(), i64_ty.into()], false);
    let wait_fn = cg.declare_runtime_fn(symbol::FUTURE_WAIT_FOR, wait_ty)?;
    let site = cg.ir().call(
        wait_fn,
        &[handle.into(), ms.into()],
        labels::LL_FUTURE_WAIT_FOR,
    )?;
    let done = expect_int(
        cg.call_basic_value(site, "axle_future_wait_for must return an i1")?,
        "axle_future_wait_for returns an i1",
    )?;

    let function = cg.current_function()?;
    let consume_bb = cg
        .ir()
        .append_in(function, labels::LL_AWAIT_TIMEOUT_CONSUME);
    let timeout_bb = cg
        .ir()
        .append_in(function, labels::LL_AWAIT_TIMEOUT_EXPIRED);
    let merge_bb = cg.ir().append_in(function, labels::LL_AWAIT_TIMEOUT_MERGE);
    cg.ir().cond_br(done, consume_bb, timeout_bb)?;

    cg.ir().position(consume_bb);
    let await_ty = i64_ty.fn_type(&[i64_ty.into()], false);
    let await_fn = cg.declare_runtime_fn(symbol::CORO_AWAIT, await_ty)?;
    let v_site = cg
        .ir()
        .call(await_fn, &[handle.into()], labels::LL_CORO_AWAIT_CALL)?;
    let raw = expect_int(
        cg.call_basic_value(v_site, "the await runtime entry must return an i64")?,
        "await runtime entry returns an i64",
    )?;
    // Poll BEFORE narrowing: a coroutine that finished exceptionally
    // re-stashes its exception and the thunk hands back `i64 0`, so a
    // composite `narrow` would `inttoptr(0)` and load from null. The poll
    // diverts the throwing consume path to the unwind landing pad before
    // any box is dereferenced (mirror of `await_expr`).
    let cleanups = crate::hir_codegen::exceptions::cleanups_for_node(cg, node_id);
    crate::hir_codegen::exceptions::emit_post_call_unwind_check(cg, cleanups)?;
    let resolved = narrow_i64_to_hir_type(cg, raw, result_ty)?;
    let consume_end = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::AWAIT_TIMEOUT_NO_INSERT_BLOCK))?;
    cg.ir().br(merge_bb)?;

    cg.ir().position(timeout_bb);
    let cancel_ty = cg.context.void_type().fn_type(&[i64_ty.into()], false);
    let cancel_fn = cg.declare_runtime_fn(symbol::FUTURE_CANCEL, cancel_ty)?;
    cg.ir()
        .call(cancel_fn, &[handle.into()], labels::LL_FUTURE_CANCEL)?;
    // The expiry edge raises `TimeoutException` into the thread slot;
    // the single post-merge poll below routes it to an enclosing catch
    // or propagates it. The phi value on this edge is `undef` — never
    // read, since the poll always diverts (the slot is non-empty).
    let raise_ty = cg.context.void_type().fn_type(&[], false);
    let raise_fn = cg.declare_runtime_fn(symbol::RAISE_TIMEOUT, raise_ty)?;
    cg.ir().call(raise_fn, &[], labels::LL_RAISE_TIMEOUT)?;
    let fb = cg.undef_of(resolved.get_type())?;
    let timeout_end = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::AWAIT_TIMEOUT_NO_INSERT_BLOCK))?;
    cg.ir().br(merge_bb)?;

    cg.ir().position(merge_bb);
    // Both edges reach the merge unconditionally — the expiry arm carries an
    // `undef` the post-merge poll guarantees is never read.
    let joined = Diamond::seal(
        &cg.ir(),
        resolved.get_type(),
        (Some(resolved), Some(consume_end)),
        (Some(fb), Some(timeout_end)),
        labels::LL_AWAIT_TIMEOUT_PHI,
    )?;
    // Routes the expiry edge's raised `TimeoutException` to an enclosing
    // catch or propagates it. The consume edge was already polled before
    // its narrow, so it only reaches here exception-free. Emitted after the
    // join so the φ stays the merge block's first instruction.
    let cleanups = crate::hir_codegen::exceptions::cleanups_for_node(cg, node_id);
    crate::hir_codegen::exceptions::emit_post_call_unwind_check(cg, cleanups)?;
    Ok(joined)
}

/// Convert the `i64` returned by the await runtime entry into a value of
/// `target_ty`. Inverse of `super::thunk::widen_value_to_i64` — the
/// `pub(super)` visibility exists so the symmetry tests in
/// `super::tests` can drive the pair directly.
pub(super) fn narrow_i64_to_hir_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: IntValue<'ctx>,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match target_ty {
        HirType::Unit => Ok(cg.unit_placeholder()),
        HirType::Bool => Ok(cg
            .ir()
            .int_truncate(raw, cg.context.bool_type(), labels::LL_AWAIT_TRUNC_BOOL)?
            .into()),
        HirType::I8 => Ok(cg
            .ir()
            .int_truncate(raw, cg.context.i8_type(), labels::LL_AWAIT_TRUNC_I8)?
            .into()),
        HirType::I16 => Ok(cg
            .ir()
            .int_truncate(raw, cg.context.i16_type(), labels::LL_AWAIT_TRUNC_I16)?
            .into()),
        HirType::I32 => Ok(cg
            .ir()
            .int_truncate(raw, cg.context.i32_type(), labels::LL_AWAIT_TRUNC_I32)?
            .into()),
        // `char` is a 32-bit Unicode codepoint — truncate back to i32
        // (the widen side zero-extended it). Mirror of `widen_value_to_i64`.
        HirType::Char => Ok(cg
            .ir()
            .int_truncate(raw, cg.context.i32_type(), labels::LL_AWAIT_TRUNC_I32)?
            .into()),
        HirType::I64 => Ok(raw.into()),
        HirType::F32 => {
            let f64v = expect_float(
                cg.ir()
                    .bit_cast(raw, cg.context.f64_type(), labels::LL_AWAIT_F64_BITS)?,
                "await F32 narrow f64-bit pattern is f64",
            )?;
            let f32v =
                cg.ir()
                    .float_trunc(f64v, cg.context.f32_type(), labels::LL_AWAIT_F64_TO_F32)?;
            Ok(f32v.into())
        }
        HirType::F64 => {
            Ok(cg
                .ir()
                .bit_cast(raw, cg.context.f64_type(), labels::LL_AWAIT_F64_BITS)?)
        }
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::String => Ok(cg
            .ir()
            .int_to_ptr(
                raw,
                cg.context.ptr_type(AddressSpace::default()),
                labels::LL_AWAIT_TO_PTR,
            )?
            .into()),
        // A stdlib handle class IS an i64 at the LLVM level (the
        // registry handle) — `Future<Socket>` resolves to it raw.
        HirType::User(id) if cg.hir.stdlib_handle_classes.contains(id) => Ok(raw.into()),
        // Composite results were boxed by the thunk via
        // `axle_spawn_args_alloc`. Mirror that: inttoptr to a struct
        // pointer, load the value, free the box. The user-visible
        // semantic is "the box exists exactly long enough for the
        // await to copy out" — same lifetime contract as the spawn
        // args struct.
        HirType::Tuple(_) | HirType::User(_) | HirType::Array { .. } => {
            unbox_composite_result(cg, raw, target_ty)
        }
        // Symmetric with `thunk::widen_value_to_i64`'s catch-all: sema's
        // async return-type gate (E0729) rejects any handle type the i64
        // round-trip can't carry, so reaching here is a sema↔codegen
        // drift, not a user-facing feature gap — surface it as an
        // internal error, the same class the widen side uses.
        other => Err(internal_err(msg::await_cannot_produce(other))),
    }
}

/// Inverse of `super::thunk::box_composite_result`. Cast the i64
/// handle to a struct pointer, load the value, free the heap box
/// (paired by size with the matching `axle_spawn_args_alloc`), and return
/// the SSA value.
fn unbox_composite_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: IntValue<'ctx>,
    target_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let i64_ty = cg.context.i64_type();
    let llvm_ty = cg.mcg.type_mapper.map(target_ty)?;
    let size_const = llvm_ty
        .size_of()
        .ok_or_else(|| internal_err(msg::AWAIT_COMPOSITE_NO_SIZEOF))?;
    let box_ptr = cg.ir().int_to_ptr(raw, ptr_ty, labels::LL_AWAIT_TO_PTR)?;
    let value = cg.ir().load(llvm_ty, box_ptr, labels::LL_AWAIT_BOX_LOAD)?;
    let free_fn_ty = cg
        .context
        .void_type()
        .fn_type(&[ptr_ty.into(), i64_ty.into()], false);
    let free_fn = cg.declare_runtime_fn(symbol::SPAWN_ARGS_FREE, free_fn_ty)?;
    cg.ir().call(
        free_fn,
        &[box_ptr.into(), size_const.into()],
        labels::LL_AWAIT_BOX_FREE,
    )?;
    Ok(value)
}
