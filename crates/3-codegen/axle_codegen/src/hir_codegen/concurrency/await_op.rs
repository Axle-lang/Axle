//! Handle-consumption lowering: `await` on a `Future<T>` calls the one door
//! `axle_await` — which parks or drives by what the *caller* is, whatever
//! backs the handle — and narrows the resulting `i64` back to the
//! expression's HIR type.
//! (A `Thread` is consumed by `.join()`, a native on the class reaching
//! `axle_thread_await`; `.join()` on a `Future<T>` is E0719, so no such node
//! arrives here.) Also hosts the two non-consuming handle peeks: the
//! machine's readiness guard and `t.isAlive()`.
//!
//! Every entry that can park the caller (`axle_await`, `axle_coro_wait_for`)
//! goes through [`RuntimeCall`]: a context switch is where another task moves
//! the cached arena chunk and reallocates a buffer a cached load points into,
//! and the door flushes the one and forgets the other around the call. The two
//! peeks touch only the task table and never park, so they are a plain call
//! that keeps the cursor and the cached loads. Their catalogue row still says
//! they *write* that table: the answer moves under another thread, and a
//! read-only summary would let LLVM lift a peek out of the loop polling it.
//!
//! Named `await_op` rather than `await` because the latter is a
//! reserved keyword in Rust 2018+ and can't be used as an
//! unescaped module path.

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir::{HirExpr, HirType, UnwindReplay};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::ir::{Cond, Int, Value};
use axle_codegen_kernel::regions::{CondBranch, CondBranchLabels};
use axle_codegen_kernel::widths::Abi64Encoding;

use super::abi64_map::abi64_encoding_of;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::exceptions::emit_post_call_unwind_check;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::runtime::returned;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Extract an `Int` from a `Value`, returning
/// `internal_err` if the value is not integer-typed. Concurrency
/// handles are i64 by ABI contract; a non-integer here means sema
/// and codegen drifted.
fn require_int_handle(v: Value<'_>) -> Result<Int<'_>, CodegenError> {
    v.as_int()
        .ok_or_else(|| internal_err(msg::AWAIT_HANDLE_NOT_INT))
}

pub(in crate::hir_codegen) fn await_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    result_ty: &HirType,
    unwind: UnwindReplay<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = require_int_handle(handle)?;

    // The backing (stackful task or state machine) is a run-time fact of the
    // handle table, so one door serves every `Future<T>`.
    let raw_i64 = consume(cg, handle_i64)?;
    emit_post_call_unwind_check(cg, unwind)?;

    narrow_i64_to_hir_type(cg, raw_i64, result_ty)
}

/// Emit the consuming `axle_await(handle)` and answer the widened result,
/// through the runtime-call door because the verb may park this context.
fn consume<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let raw = RuntimeCall::new(cg, symbol::AWAIT)
        .arg(handle)
        .build_basic(labels::LL_HANDLE_AWAIT_CALL)?;
    returned::narrow(raw, symbol::AWAIT)
}

/// The async machine's re-entry guard — `true` once consuming the handle
/// would not block. Calls `axle_coro_is_done(handle) -> i1`.
///
/// Read as `if !is_done { yield }`. The peek also records the parked-on handle
/// during a resume, which parks the machine instead of re-resuming it each
/// round.
pub(in crate::hir_codegen) fn handle_is_done<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    peek(cg, handle, symbol::CORO_IS_DONE, labels::LL_HANDLE_IS_DONE)
}

/// `t.isAlive()` — non-consuming liveness peek. Lowers the `Future<T>`
/// handle and calls `axle_task_is_alive(handle) -> i1`.
pub(in crate::hir_codegen) fn handle_is_alive<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    peek(
        cg,
        handle,
        symbol::TASK_IS_ALIVE,
        labels::LL_HANDLE_IS_ALIVE,
    )
}

/// Emit one non-driving `handle -> i1` peek, labelled per question.
///
/// No unwind poll: a peek touches only the handle's task-table row and cannot
/// leave an exception in the thread slot.
fn peek<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &HirExpr,
    runtime_symbol: &str,
    label: &str,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = require_int_handle(cg.lower_expr(handle)?)?;
    let peek_fn = cg.declare_runtime(runtime_symbol)?;
    let site = cg.ir().call(peek_fn, &CallArgs::new().and(handle), label)?;
    cg.call_basic_value(site, msg::runtime_basic_call_returned_void(runtime_symbol))
}

/// `fut.timeout(ms)` — wait until the handle resolves (consume + narrow the
/// value) or the deadline hits, in which case the handle is cancelled and
/// `TimeoutException` is raised. Cancelling a spawned task stops waiting on it
/// while it runs on; only an OS thread handle is refused, by a raise from
/// `axle_coro_wait_for`. The consume path is polled *before* narrowing — a
/// composite result must not dereference the thunk's null-on-throw box — and
/// the expiry path's raise surfaces through the post-merge poll, so an
/// enclosing `try`/`catch` catches either with no second control channel.
pub(in crate::hir_codegen) fn await_timeout<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    millis: &HirExpr,
    result_ty: &HirType,
    unwind: UnwindReplay<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = require_int_handle(cg.lower_expr(fut)?)?;
    let ms_raw = require_int_handle(cg.lower_expr(millis)?)?;
    let i64_ty = cg.types().int(IntBits::B64);
    let ms = if ms_raw.bits() == 64 {
        ms_raw
    } else {
        cg.ir()
            .int_s_extend(ms_raw, i64_ty, labels::LL_TIMER_MS_SEXT)?
    };
    let waited = RuntimeCall::new(cg, symbol::CORO_WAIT_FOR)
        .arg(handle)
        .arg(ms)
        .build_basic(labels::LL_CORO_WAIT_FOR)?;
    // The callee's ABI declares an `i1`, which is what the assumption rests on.
    let done = Cond::assume(returned::narrow::<Int>(waited, symbol::CORO_WAIT_FOR)?);
    // A refused OS thread handle answers `true` with a raise in flight: poll
    // before the consume edge calls `axle_await` on it.
    emit_post_call_unwind_check(cg, unwind)?;

    let region = CondBranch::open(
        &cg.ir(),
        done,
        CondBranchLabels {
            then: labels::LL_AWAIT_TIMEOUT_CONSUME,
            els: labels::LL_AWAIT_TIMEOUT_EXPIRED,
            join: labels::LL_AWAIT_TIMEOUT_MERGE,
        },
    )?;

    // ── the handle settled in time: consume it ──────────────────────────────
    let raw = consume(cg, handle)?;
    emit_post_call_unwind_check(cg, unwind)?;
    let resolved = narrow_i64_to_hir_type(cg, raw, result_ty)?;
    let region = region.otherwise(&cg.ir(), Some(resolved))?;

    // ── the wait expired: cancel, then raise ─────────────────────────────────
    RuntimeCall::new(cg, symbol::CORO_CANCEL)
        .arg(handle)
        .build(labels::LL_CORO_CANCEL)?;
    // The expiry edge raises `TimeoutException` into the thread slot; the
    // single post-merge poll below routes it to an enclosing catch or
    // propagates it. This edge's φ value is an `undef` the poll guarantees is
    // never read, the slot being non-empty by then.
    RuntimeCall::new(cg, symbol::RAISE_TIMEOUT).build(labels::LL_RAISE_TIMEOUT)?;
    let expired = cg.undef_of(resolved.repr())?;

    let joined = region.seal(
        &cg.ir(),
        resolved.repr(),
        Some(expired),
        labels::LL_AWAIT_TIMEOUT_PHI,
    )?;

    // Routes the expiry edge's raised `TimeoutException` to an enclosing catch
    // or propagates it. The consume edge was already polled before its narrow,
    // so it only reaches here exception-free. Emitted after the join so the φ
    // stays the merge block's first instruction.
    emit_post_call_unwind_check(cg, unwind)?;
    Ok(joined)
}

/// Convert the `i64` returned by the await runtime entry into a value of
/// `target_ty`. The exact inverse of `super::thunk::widen_value_to_i64`, and
/// inverse by construction rather than by agreement: both read the encoding
/// `abi64_map` derives from the type, and the kernel's `widen_to_abi64` /
/// `narrow_from_abi64` are two projections of that one value.
///
/// The `pub(super)` visibility exists so the symmetry tests in `super::tests`
/// can drive the pair directly.
pub(super) fn narrow_i64_to_hir_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: Int<'ctx>,
    target_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(encoding) = abi64_encoding_of(cg, target_ty) else {
        return Err(internal_err(msg::await_cannot_produce(target_ty)));
    };
    // The kernel moves a box's *address*; loading the value out of it and
    // freeing it is this side's, because the allocator symbol is.
    if encoding.needs_box() {
        return unbox_composite_result(cg, raw, target_ty);
    }
    // `Unit` decodes to the conventional zero, which is not a value the rest
    // of codegen can use — the unit placeholder is.
    if matches!(encoding, Abi64Encoding::Unit) {
        return Ok(cg.unit_placeholder());
    }
    Ok(cg
        .ir()
        .narrow_from_abi64(raw, encoding, labels::LL_AWAIT_ABI64)?)
}

/// Inverse of `super::thunk::box_composite_result`. Cast the i64
/// handle to a struct pointer, load the value, free the heap box
/// (paired by size with the matching `axle_spawn_args_alloc`), and return
/// the SSA value.
fn unbox_composite_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: Int<'ctx>,
    target_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let ptr_ty = cg.pointer_type();
    let llvm_ty = cg.mcg.type_mapper.map(target_ty)?;
    let size_const = cg
        .ir()
        .type_size_i64(llvm_ty, labels::LL_AWAIT_BOX_SIZE)
        .map_err(|_| internal_err(msg::AWAIT_COMPOSITE_NO_SIZEOF))?;
    let box_ptr = cg.ir().int_to_ptr(raw, ptr_ty, labels::LL_AWAIT_TO_PTR)?;
    let value = cg.ir().load(llvm_ty, box_ptr, labels::LL_AWAIT_BOX_LOAD)?;
    RuntimeCall::new(cg, symbol::SPAWN_ARGS_FREE)
        .arg(box_ptr)
        .arg(size_const)
        .build(labels::LL_AWAIT_BOX_FREE)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{HirExprKind, HirNodeId, HirProgram};

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::*;
    use crate::hir_codegen::CodegenOptions;

    /// A `ProgramCodegen` over an empty program, positioned in a host function,
    /// holding a cached load of local 7.
    fn cg_with_cached_load<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let mut cg = ProgramCodegen::new_with_opts(
            context,
            "await_op_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let host_ty = FnParams::new().fn_type_void(context.types());
        let host = cg
            .mcg
            .module
            .declare_function("await_op_host", host_ty, None);
        let entry = cg.ir().append_in(host, "entry");
        cg.ir().position(entry);
        let seed = cg.unit_placeholder();
        cg.record_local_load(7, seed);
        cg
    }

    fn handle_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(1),
        )
    }

    /// A peek reads a row of the task table and runs no user code, so the loads
    /// this frame cached stay valid across it.
    #[test]
    fn test_peek_keeps_the_loads_cached_before_it() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_cached_load(&context, &hir);

        handle_is_done(&mut cg, &handle_expr()).expect("the readiness peek must lower");
        handle_is_alive(&mut cg, &handle_expr()).expect("the liveness peek must lower");

        assert!(
            cg.cached_local_load(7).is_some(),
            "a peek must not drop the cached loads"
        );
    }

    /// The consuming verb may park this context while another task runs, so it
    /// drops every cached load — the contrast that gives the peek test meaning.
    #[test]
    fn test_consume_drops_the_loads_cached_before_it() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_cached_load(&context, &hir);
        let handle = cg
            .lower_expr(&handle_expr())
            .expect("the handle literal must lower")
            .as_int()
            .expect("a handle is an integer");

        consume(&mut cg, handle).expect("the consuming await must lower");

        assert!(
            cg.cached_local_load(7).is_none(),
            "a call that can park must drop the cached loads"
        );
    }
}
