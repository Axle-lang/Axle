//! Scope-exit cleanup statement lowerings.
//!
//! The compiler-inserted teardown statements `drop_insertion` stamps on
//! the HIR (`StringFree`, `MutexDestroy`, `StackDtor`) lower to a single
//! runtime call / destructor invocation each. They live here, beside the
//! `dispatcher`, so the dispatcher stays a pure router (the `free_stmt` /
//! `array_free` siblings already own `Free` / `FreeArray` / `DropArray` /
//! `DropOwnedObject`).
//!
//! Each `lower_*` handler returns `Result<(), …>` (the dispatcher-handler
//! exception to the `lower_`/`emit_` naming rule).

use axle_common::abi::symbol;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};

use crate::alloc::dtor;
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::runtime_call::RuntimeCall;
use crate::ProgramCodegen;

/// `HirStmtKind::StringFree(e)` lowering — emit `axle_string_free(ptr)`
/// on the buffer behind an owned `AxleString` binding.
pub(crate) fn lower_string_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &axle_hir::expr::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr = v.expect_pointer("string_free")?;
    RuntimeCall::new(cg, symbol::STRING_FREE)
        .arg(ptr)
        .build(labels::LL_FFI_STR_FREE_CALL)?;
    Ok(())
}

/// `HirStmtKind::MutexDestroy(e)` lowering — emit
/// `axle_mutex_destroy(lock_ptr)` so the runtime registry releases its
/// per-key entry at the owning scope-exit.
pub(crate) fn lower_mutex_destroy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &axle_hir::expr::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr = v.expect_pointer("mutex_destroy")?;
    RuntimeCall::new(cg, symbol::MUTEX_DESTROY)
        .arg(ptr)
        .build(labels::LL_SYNC_CALL)?;
    Ok(())
}

/// `HirStmtKind::CloseStdlibHandle { handle, teardown }` lowering — emit a
/// single `close(handle)` call to the handle class's native teardown FFI
/// (`__axle_stdlib_<mod>_<Class>_close`). Reuses the ordinary call path
/// (`expr::calls::lower_call` on the teardown's `FunctionId`) so the
/// throwing FFI's exception slot and its post-call poll are handled exactly
/// as for a user-written `handle.close()` — the poll is dead code here since
/// `close` never actually throws.
///
/// The statement is a dedicated cleanup node (not an `Expression(Call)`), so
/// sema's non-silence exception checker never sees it, mirroring how a throwing
/// user `~T()` rides [`lower_stack_dtor`].
pub(crate) fn lower_close_stdlib_handle<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &axle_hir::expr::HirExpr,
    teardown: axle_hir_core::ids::FunctionId,
) -> Result<(), CodegenError> {
    // Synthesize `close(handle)` and lower it through `cg.lower_expr`, so the
    // teardown matches a user-written `handle.close()` — same callee resolution,
    // throwing-FFI slot ABI and post-call poll — with nothing re-derived here.
    let close_call = HirExpr::new(
        handle.id,
        handle.span,
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(teardown),
            args: vec![handle.clone()],
            callee_span: handle.span,
            effect: CallEffect::default(),
        }),
    );
    cg.lower_expr(&close_call)?;
    Ok(())
}

/// `HirStmtKind::CancelFutureHandle { handle }` lowering — emit
/// `axle_coro_cancel(handle)`, the runtime's handle-death verb, at the exit of
/// the frame that dropped a `Future<T>` nobody joins.
///
/// It abandons a live task (the outcome is released when it settles) and
/// releases a settled one outright, so the value an abandoned program leaves
/// behind is freed. It skips a handle whose row is already gone, which is what
/// makes it a no-op on the exit path of a frame that awaited the handle first.
pub(crate) fn lower_cancel_future_handle<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &HirExpr,
) -> Result<(), CodegenError> {
    let value = cg.lower_expr(handle)?;
    // A handle crosses as the `i64` index it is; anything else means sema and
    // codegen disagree about the operand.
    let handle = value
        .as_int()
        .ok_or_else(|| internal_err(msg::CANCEL_HANDLE_NOT_INT))?;
    RuntimeCall::new(cg, symbol::CORO_CANCEL)
        .arg(handle)
        .build(labels::LL_CORO_CANCEL)?;
    Ok(())
}

/// `HirStmtKind::StackDtor { class, ptr }` lowering — call the user
/// destructor `<class>::__dtor(ptr)` at frame pop. No `free` follows :
/// the alloca is reclaimed by the LLVM frame.
pub(crate) fn lower_stack_dtor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: axle_hir_core::ids::TypeId,
    ptr: &axle_hir::expr::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr)?;
    let ptr_val = v.expect_pointer("stack_dtor")?;
    dtor::emit_required(cg, class, ptr_val)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::error::{msg, CodegenError};

    fn sp() -> Span {
        Span::dummy()
    }

    fn ptr_param_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Ptr(None),
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    fn fn_with_ptr_param(name: &str, stmt: HirStmt) -> HirFunction {
        HirFunction {
            name: name.into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::Ptr(None),
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![stmt], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// The `i64` handle index a `CancelFutureHandle` operand crosses as — a
    /// pointer here would be a sema↔codegen disagreement the lowering rejects.
    fn handle_param_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    fn fn_with_i64_param(name: &str, stmt: HirStmt) -> HirFunction {
        HirFunction {
            name: name.into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "h".into(),
                ty: HirType::I64,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![stmt], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    fn compile(hir: &HirProgram, name: &str) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, name).expect("must compile");
        module.verify().expect("IR must verify");
        module.ir_text()
    }

    /// `StringFree` must lower to a direct call to the runtime's
    /// string-free symbol on the operand pointer — not, say, the
    /// generic heap `free` (that would skip whatever string-specific
    /// bookkeeping the runtime symbol owns).
    #[test]
    fn test_lower_string_free_calls_runtime_string_free_symbol() {
        let stmt = HirStmt::new(HirStmtKind::StringFree(ptr_param_expr()), sp());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_ptr_param("f", stmt));
        let ir = compile(&hir, "string_free");
        assert!(
            ir.contains(&format!("call void @{}(ptr", symbol::STRING_FREE)),
            "StringFree must call the runtime string-free symbol on the pointer:\n{ir}"
        );
    }

    /// `MutexDestroy` must lower to a direct call to the runtime's
    /// mutex-destroy symbol on the lock pointer.
    #[test]
    fn test_lower_mutex_destroy_calls_runtime_mutex_destroy_symbol() {
        let stmt = HirStmt::new(HirStmtKind::MutexDestroy(ptr_param_expr()), sp());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_ptr_param("f", stmt));
        let ir = compile(&hir, "mutex_destroy");
        assert!(
            ir.contains(&format!("call void @{}(ptr", symbol::MUTEX_DESTROY)),
            "MutexDestroy must call the runtime mutex-destroy symbol on the pointer:\n{ir}"
        );
    }

    /// `CancelFutureHandle { handle }` must lower to a direct call to the
    /// runtime's handle-death symbol on the `i64` index — the verb a `.timeout`
    /// expiry edge also uses — so the task a `Future<T>` local dies with is
    /// abandoned and the result it settles is released rather than leaked.
    #[test]
    fn test_lower_cancel_future_handle_calls_runtime_coro_cancel_symbol() {
        let stmt = HirStmt::new(
            HirStmtKind::CancelFutureHandle {
                handle: handle_param_expr(),
            },
            sp(),
        );
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_i64_param("f", stmt));
        let ir = compile(&hir, "cancel_future_handle");
        assert!(
            ir.contains(&format!("call void @{}(i64", symbol::CORO_CANCEL)),
            "CancelFutureHandle must call the runtime coro-cancel symbol on the i64 handle:\n{ir}"
        );
    }

    /// `StackDtor { class, ptr }` must call the class's registered
    /// `__dtor` directly — no runtime `free` call, since the alloca is
    /// reclaimed by the LLVM frame rather than the heap allocator.
    #[test]
    fn test_lower_stack_dtor_calls_registered_class_destructor() {
        let mut hir = HirProgram::new();
        let class_id = hir.push_type(HirTypeDef::Class {
            name: "Cell".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let dtor = HirFunction {
            name: "Cell::__dtor".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "self".into(),
                ty: HirType::Ptr(None),
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        hir.push_function(dtor);
        let stmt = HirStmt::new(
            HirStmtKind::StackDtor {
                class: class_id,
                ptr: ptr_param_expr(),
            },
            sp(),
        );
        hir.push_function(fn_with_ptr_param("f", stmt));
        let ir = compile(&hir, "stack_dtor");
        assert!(
            ir.contains("call void @\"Cell::__dtor\"(ptr"),
            "StackDtor must call the class's registered destructor by its exact symbol:\n{ir}"
        );
        assert!(
            !ir.contains(&format!("call void @{}", symbol::FREE)),
            "StackDtor must not also emit a runtime free — the alloca is frame-reclaimed:\n{ir}"
        );
    }

    /// A class with no registered `__dtor` (no explicit `destructor`
    /// block, no `<Class>::__dtor` function) reaching `StackDtor` is a
    /// codegen↔HIR-indices contract violation. Must surface a typed
    /// internal error rather than a panic on the missing lookup.
    #[test]
    fn test_lower_stack_dtor_missing_destructor_returns_internal_err() {
        let mut hir = HirProgram::new();
        let class_id = hir.push_type(HirTypeDef::Class {
            name: "Empty".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let stmt = HirStmt::new(
            HirStmtKind::StackDtor {
                class: class_id,
                ptr: ptr_param_expr(),
            },
            sp(),
        );
        hir.push_function(fn_with_ptr_param("f", stmt));
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "stack_dtor_missing")
            .expect_err("a class with no registered destructor must fail");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }

    /// Lowers `hir` and returns the errors it was refused with.
    fn refusals(hir: &HirProgram, name: &str) -> Vec<CodegenError> {
        let ctx = Context::new();
        compile_hir_to_module(hir, &ctx, name).expect_err("the operand must be refused")
    }

    /// A `string_free` operand is a pointer; an integer there is a sema↔codegen
    /// type disagreement, refused rather than handed to the runtime.
    #[test]
    fn test_lower_string_free_on_an_integer_operand_returns_internal_err() {
        let stmt = HirStmt::new(HirStmtKind::StringFree(handle_param_expr()), sp());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_i64_param("f", stmt));
        let errs = refusals(&hir, "string_free_integer");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "{errs:?}"
        );
    }

    /// A `mutex_destroy` operand is the lock pointer; an integer is refused the
    /// same way as for `string_free`.
    #[test]
    fn test_lower_mutex_destroy_on_an_integer_operand_returns_internal_err() {
        let stmt = HirStmt::new(HirStmtKind::MutexDestroy(handle_param_expr()), sp());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_i64_param("f", stmt));
        let errs = refusals(&hir, "mutex_destroy_integer");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "{errs:?}"
        );
    }

    /// A cancelled future crosses as its `i64` index; a pointer there is refused
    /// with the message that states that contract.
    #[test]
    fn test_lower_cancel_future_handle_on_a_pointer_operand_returns_the_handle_message() {
        let stmt = HirStmt::new(
            HirStmtKind::CancelFutureHandle {
                handle: ptr_param_expr(),
            },
            sp(),
        );
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_ptr_param("f", stmt));
        let errs = refusals(&hir, "cancel_handle_pointer");
        assert!(
            errs.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if message == msg::CANCEL_HANDLE_NOT_INT
            )),
            "{errs:?}"
        );
    }

    /// `CloseStdlibHandle` is one call to the handle's teardown with the handle as
    /// its only argument: a second call would release a registry slot twice.
    #[test]
    fn test_lower_close_stdlib_handle_calls_the_teardown_once_with_the_handle() {
        let mut hir = HirProgram::new();
        let teardown = hir.push_function(HirFunction {
            name: "Handle::close".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "h".into(),
                ty: HirType::I64,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            effective_return_type: HirType::Unit,
            body: HirBlock::new(Vec::new(), sp()),
            span: sp(),
            ..Default::default()
        });
        let stmt = HirStmt::new(
            HirStmtKind::CloseStdlibHandle {
                handle: handle_param_expr(),
                teardown,
            },
            sp(),
        );
        hir.push_function(fn_with_i64_param("f", stmt));
        let ir = compile(&hir, "close_stdlib_handle");
        let calls = ir
            .lines()
            .filter(|line| line.contains("call") && line.contains("@\"Handle::close\"(i64"))
            .count();
        assert_eq!(calls, 1, "{ir}");
    }
}
