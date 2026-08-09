//! Scope-exit cleanup statement lowerings.
//!
//! The compiler-inserted teardown statements `drop_insertion` stamps on
//! the HIR (`StringFree`, `MutexDestroy`, `StackDtor`) lower to a single
//! runtime call / destructor invocation each. They live here, beside the
//! `dispatcher`, so the dispatcher stays a pure router (the `free_stmt` /
//! `array_free` siblings already own `Free` / `FreeArray` / `DropArray` /
//! `DropOwnedObject`). Each `lower_*` handler returns `Result<(), …>`
//! (the dispatcher-handler exception to the `lower_`/`emit_` naming rule).

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;

/// `HirStmtKind::StringFree(e)` lowering — emit `axle_string_free(ptr)`
/// on the buffer behind an owned `AxleString` binding.
pub(in crate::hir_codegen) fn lower_string_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr = v.expect_pointer("string_free")?;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::STRING_FREE,
        RuntimeReturn::Void,
    )
    .arg_ptr(ptr)
    .build(crate::labels::LL_FFI_STR_FREE_CALL)?;
    Ok(())
}

/// `HirStmtKind::MutexDestroy(e)` lowering — emit
/// `axle_mutex_destroy(lock_ptr)` so the runtime registry releases its
/// per-key entry at the owning scope-exit.
pub(in crate::hir_codegen) fn lower_mutex_destroy<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operand: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr = v.expect_pointer("mutex_destroy")?;
    RuntimeCall::new(
        cg,
        axle_common::abi::symbol::MUTEX_DESTROY,
        RuntimeReturn::Void,
    )
    .arg_ptr(ptr)
    .build(crate::labels::LL_SYNC_CALL)?;
    Ok(())
}

/// `HirStmtKind::CloseStdlibHandle { handle, teardown }` lowering — emit a
/// single `close(handle)` call to the handle class's native teardown FFI
/// (`__axle_stdlib_<mod>_<Class>_close`). Reuses the ordinary call path
/// (`expr::calls::lower_call` on the teardown's `FunctionId`) so the
/// throwing FFI's exception slot and its post-call poll are handled exactly
/// as for a user-written `handle.close()` — the poll is dead code here since
/// `close` never actually throws. The statement is a dedicated cleanup node
/// (not an `Expression(Call)`), so sema's non-silence exception checker never
/// sees it, mirroring how a throwing user `~T()` rides [`lower_stack_dtor`].
pub(in crate::hir_codegen) fn lower_close_stdlib_handle<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: &axle_hir::HirExpr,
    teardown: axle_hir::FunctionId,
) -> Result<(), CodegenError> {
    // Synthesize `close(handle)` and lower it through the ordinary expression
    // path (`cg.lower_expr`), so the teardown is emitted identically to a
    // user-written `handle.close()` — same callee resolution, same throwing-FFI
    // exception-slot ABI, same (dead-here) post-call poll — without this
    // statement lowering re-deriving any of it.
    let close_call = axle_hir::HirExpr::new(
        handle.id,
        handle.span,
        axle_hir::HirType::Unit,
        axle_hir::HirExprKind::Call(axle_hir::HirCallExpr {
            target: axle_hir::HirCallTarget::Function(teardown),
            args: vec![handle.clone()],
            callee_span: handle.span,
            effect: axle_hir::CallEffect::default(),
        }),
    );
    cg.lower_expr(&close_call)?;
    Ok(())
}

/// `HirStmtKind::StackDtor { class, ptr }` lowering — call the user
/// destructor `<class>::__dtor(ptr)` at frame pop. No `free` follows :
/// the alloca is reclaimed by the LLVM frame.
pub(in crate::hir_codegen) fn lower_stack_dtor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class: axle_hir::TypeId,
    ptr: &axle_hir::HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr)?;
    let ptr_val = v.expect_pointer("stack_dtor")?;
    let Some(&dtor_fid) = cg.indices.destructors.get(&class) else {
        return Err(internal_err(msg::stack_dtor_no_destructor(class)));
    };
    let dtor_fn = cg.resolve_function(dtor_fid)?;
    cg.ir().call(
        dtor_fn,
        &[ptr_val.into()],
        crate::labels::LL_REFCOUNT_DTOR_CALL,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::error::CodegenError;
    use crate::hir_codegen::compile_hir_to_module;
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram, HirStmt,
        HirStmtKind, HirType, HirTypeDef, ParamId,
    };
    use inkwell::context::Context;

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

    fn compile(hir: &HirProgram, name: &str) -> String {
        let ctx = Context::create();
        let module = compile_hir_to_module(hir, &ctx, name).expect("must compile");
        module.verify().expect("IR must verify");
        module.print_to_string().to_string()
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
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "stack_dtor_missing")
            .expect_err("a class with no registered destructor must fail");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }
}
