//! Handle-consumption lowering: `await` on a `Future<T>` calls the one door
//! `axle_await`, which parks or drives according to what the *caller* is,
//! whatever backs the handle, and narrows the `i64` back to the expression's
//! HIR type. (A `Thread` is consumed by `.join()` through `axle_thread_await`; `.join()` on
//! a `Future<T>` is E0719, so no such node arrives here.) Also hosts the two
//! non-consuming peeks: the machine's readiness guard and `t.isAlive()`.
//!
//! Every entry that can park the caller (`axle_await`, `axle_coro_wait_until`)
//! goes through [`RuntimeCall`]: a context switch is where another task moves
//! the cached arena chunk and reallocates a buffer a cached load points into,
//! and the door flushes the one and forgets the other. The peeks touch only the
//! task table and never park, so they are a plain call keeping the cursor and
//! the cached loads. Their catalogue row says they *write* that table: the
//! answer moves under another thread, and a read-only summary would let LLVM
//! lift a peek out of the loop polling it.
//!
//! Named `await_op` because `await` is a reserved keyword in Rust 2018+.

use axle_common::abi::symbol;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirWaitOver, UnwindReplay};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::{Cond, Int, Value};
use axle_codegen_llvm_kernel::regions::{CondBranch, CondBranchLabels};
use axle_codegen_llvm_kernel::widths::Abi64Encoding;

use super::abi64_map::abi64_encoding_of;
use crate::error::{internal_err, msg, CodegenError};
use crate::exceptions::emit_polled_unwind_check;
use crate::labels;
use crate::runtime::call_builder::RuntimeCall;
use crate::runtime::returned;
use crate::ProgramCodegen;

/// A handle is `i64` by ABI contract; anything else is sema/codegen drift.
fn require_int_handle(v: Value<'_>) -> Result<Int<'_>, CodegenError> {
    v.as_int()
        .ok_or_else(|| internal_err(msg::AWAIT_HANDLE_NOT_INT))
}

pub(crate) fn await_expr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    result_ty: &HirType,
    unwind: UnwindReplay<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = require_int_handle(handle)?;

    // The backing (task or state machine) is a run-time fact of the handle
    // table, so one door serves every `Future<T>`.
    let raw_i64 = consume(cg, handle_i64)?;
    emit_polled_unwind_check(cg, unwind)?;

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

/// The machine's re-entry guard — `true` once consuming the handle would not
/// block, or its deadline has passed.
///
/// Read as `if !over { yield }`. The peek also records the parked-on handle
/// during a resume, which parks the machine instead of re-resuming it each
/// round.
pub(crate) fn wait_is_over<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    wait: &HirWaitOver,
) -> Result<Value<'ctx>, CodegenError> {
    let label = labels::LL_HANDLE_IS_DONE;
    match &wait.deadline {
        Some(deadline) => peek(
            cg,
            &[&wait.handle, deadline],
            symbol::CORO_IS_DONE_BY,
            label,
        ),
        None => peek(cg, &[&wait.handle], symbol::CORO_IS_DONE, label),
    }
}

/// `t.isAlive()` — non-consuming liveness peek. Lowers the `Future<T>`
/// handle and calls `axle_task_is_alive(handle) -> i1`.
pub(crate) fn handle_is_alive<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    peek(
        cg,
        &[handle],
        symbol::TASK_IS_ALIVE,
        labels::LL_HANDLE_IS_ALIVE,
    )
}

/// Emit one non-driving peek over `words`, a handle and what bounds the wait on
/// it, labelled per question.
///
/// No unwind poll: a peek touches only the handle's task-table row and cannot
/// leave an exception in the thread slot.
fn peek<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    words: &[&HirExpr],
    runtime_symbol: &str,
    label: &str,
) -> Result<Value<'ctx>, CodegenError> {
    let mut args = CallArgs::new();
    for word in words {
        args = args.and(require_int_handle(cg.lower_expr(word)?)?);
    }
    let peek_fn = cg.declare_runtime(runtime_symbol)?;
    let site = cg.ir().call(peek_fn, &args, label)?;
    cg.call_basic_value(site, msg::runtime_basic_call_returned_void(runtime_symbol))
}

/// `fut.timeout(ms)` — wait until the handle resolves (consume + narrow the
/// value) or `deadline`, an instant, passes, in which case the handle is cancelled and
/// `TimeoutException` is raised. Cancelling a spawned task stops waiting on it
/// while it runs on; only an OS thread handle is refused, by a raise from
/// `axle_coro_wait_until`.
///
/// The consume path is polled *before* narrowing — a composite result must not
/// dereference the thunk's null-on-throw box — and the expiry path's raise
/// surfaces through the post-merge poll, so an enclosing `try`/`catch` catches
/// either with no second control channel.
pub(crate) fn await_timeout<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fut: &HirExpr,
    deadline: &HirExpr,
    result_ty: &HirType,
    unwind: UnwindReplay<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = require_int_handle(cg.lower_expr(fut)?)?;
    let deadline = require_int_handle(cg.lower_expr(deadline)?)?;
    let waited = RuntimeCall::new(cg, symbol::CORO_WAIT_UNTIL)
        .arg(handle)
        .arg(deadline)
        .build_basic(labels::LL_CORO_WAIT_UNTIL)?;

    // The callee's ABI declares an `i1`, which is what the assumption rests on.
    let done = Cond::assume(returned::narrow::<Int>(waited, symbol::CORO_WAIT_UNTIL)?);

    // A refused OS thread handle answers `true` with a raise in flight: poll
    // before the consume edge calls `axle_await` on it.
    emit_polled_unwind_check(cg, unwind)?;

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
    emit_polled_unwind_check(cg, unwind)?;
    let resolved = narrow_i64_to_hir_type(cg, raw, result_ty)?;
    let region = region.otherwise(&cg.ir(), Some(resolved))?;

    // ── the wait expired: cancel, then raise ─────────────────────────────────
    RuntimeCall::new(cg, symbol::CORO_CANCEL)
        .arg(handle)
        .build(labels::LL_CORO_CANCEL)?;

    // The expiry edge arms `TimeoutException`; the single post-merge poll
    // routes it, so this edge's φ `undef` is never read.
    RuntimeCall::new(cg, symbol::RAISE_TIMEOUT).build(labels::LL_RAISE_TIMEOUT)?;
    let expired = cg.undef_of(resolved.repr())?;

    let joined = region.seal(
        &cg.ir(),
        resolved.repr(),
        Some(expired),
        labels::LL_AWAIT_TIMEOUT_PHI,
    )?;

    // Routes the expiry edge's `TimeoutException`; the consume edge was polled
    // before its narrow. After the join so the φ stays the block's first
    // instruction.
    emit_polled_unwind_check(cg, unwind)?;
    Ok(joined)
}

/// Convert the `i64` returned by the await entry into a `target_ty` value: the
/// inverse of `super::launch::thunk::widen_value_to_i64` by construction, both reading
/// the encoding `abi64_map` derives and the kernel's two projections of it.
/// `pub(super)` so the symmetry tests in `super::tests` can drive the pair.
pub(super) fn narrow_i64_to_hir_type<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: Int<'ctx>,
    target_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(encoding) = abi64_encoding_of(cg, target_ty) else {
        return Err(internal_err(msg::await_cannot_produce(target_ty)));
    };
    // The kernel moves a box's *address*; loading and freeing is this side's,
    // the allocator symbol being its.
    if encoding.needs_box() {
        return unbox_composite_result(cg, raw, target_ty);
    }
    // `Unit` decodes to a zero the rest of codegen cannot use; the unit
    // placeholder it can.
    if matches!(encoding, Abi64Encoding::Unit) {
        return Ok(cg.unit_placeholder());
    }
    Ok(cg
        .ir()
        .narrow_from_abi64(raw, encoding, labels::LL_AWAIT_ABI64)?)
}

/// Inverse of `super::launch::thunk::box_composite_result`: load the value out of the
/// box the `i64` addresses and free it, by the size its
/// `axle_spawn_args_alloc` used.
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
    use axle_common::IntBits;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};

    use axle_hir::expr::HirExprKind;
    use axle_hir::program::HirProgram;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::CodegenOptions;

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
        cg.record_local_load(LocalId::new(7), seed);
        cg
    }

    fn wait_on(handle: HirExpr, deadline: Option<HirExpr>) -> HirWaitOver {
        HirWaitOver {
            handle: Box::new(handle),
            deadline: deadline.map(Box::new),
        }
    }

    /// Whether the module names the runtime entry `symbol`.
    fn names(cg: &ProgramCodegen<'_, '_>, symbol: &str) -> bool {
        cg.mcg.module.ir_text().contains(&format!("@{symbol}("))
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

        wait_is_over(&mut cg, &wait_on(handle_expr(), None)).expect("the guard must lower");
        wait_is_over(&mut cg, &wait_on(handle_expr(), Some(handle_expr())))
            .expect("the guard of a bounded wait must lower");
        handle_is_alive(&mut cg, &handle_expr()).expect("the liveness peek must lower");

        assert!(
            cg.cached_local_load(LocalId::new(7)).is_some(),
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
            cg.cached_local_load(LocalId::new(7)).is_none(),
            "a call that can park must drop the cached loads"
        );
    }

    /// A handle is an integer by ABI contract, so a pointer reaching the consuming
    /// door is drift and is refused rather than widened into a handle.
    #[test]
    fn test_require_int_handle_refuses_a_pointer_value() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_cached_load(&context, &hir);
        let pointer: Value = cg.pointer_type().const_null().into();

        assert!(
            require_int_handle(pointer).is_err(),
            "a pointer value is not a handle and must be refused"
        );
    }

    #[test]
    fn test_require_int_handle_accepts_an_integer_handle() {
        let context = Context::new();
        let hir = HirProgram::default();
        let cg = cg_with_cached_load(&context, &hir);
        let handle: Value = cg
            .ir()
            .const_exact(cg.types().int(IntBits::B64), 1)
            .expect("an i64 constant must build")
            .into();

        assert!(
            require_int_handle(handle).is_ok(),
            "an i64 handle must pass the handle gate"
        );
    }

    /// The refusal happens before the peek's entry is declared, so a refused peek
    /// leaves no call to the task table in the module.
    #[test]
    fn test_peek_refuses_a_pointer_handle_before_declaring_its_entry() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_cached_load(&context, &hir);
        let pointer_handle = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Ptr(None),
            HirExprKind::NullLiteral,
        );

        assert!(
            wait_is_over(&mut cg, &wait_on(pointer_handle, None)).is_err(),
            "the readiness peek must refuse a pointer handle"
        );
        assert!(
            !cg.mcg
                .module
                .ir_text()
                .contains(&format!("@{}(", symbol::CORO_IS_DONE)),
            "a refused peek must not declare or call its entry"
        );
    }

    /// The deadline reaches the entry that owes a wake at it; a wait without one
    /// never names that entry.
    #[test]
    fn test_wait_is_over_asks_by_the_deadline_only_when_there_is_one() {
        let context = Context::new();
        let hir = HirProgram::default();

        let mut plain = cg_with_cached_load(&context, &hir);
        wait_is_over(&mut plain, &wait_on(handle_expr(), None)).expect("the guard must lower");
        assert!(names(&plain, symbol::CORO_IS_DONE));
        assert!(!names(&plain, symbol::CORO_IS_DONE_BY));

        let mut bounded = cg_with_cached_load(&context, &hir);
        wait_is_over(&mut bounded, &wait_on(handle_expr(), Some(handle_expr())))
            .expect("the guard of a bounded wait must lower");
        assert!(names(&bounded, symbol::CORO_IS_DONE_BY));
        assert!(!names(&bounded, symbol::CORO_IS_DONE));
    }

    #[test]
    fn test_peek_declares_the_liveness_entry_it_calls() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_cached_load(&context, &hir);

        handle_is_alive(&mut cg, &handle_expr()).expect("the liveness peek must lower");

        assert!(
            cg.mcg
                .module
                .ir_text()
                .contains(&format!("@{}(", symbol::TASK_IS_ALIVE)),
            "the liveness peek must call the task table's liveness entry"
        );
    }

    #[test]
    fn test_consume_declares_the_await_entry_it_calls() {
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
            cg.mcg
                .module
                .ir_text()
                .contains(&format!("@{}(", symbol::AWAIT)),
            "the consuming await must call the runtime's await entry"
        );
    }
}
