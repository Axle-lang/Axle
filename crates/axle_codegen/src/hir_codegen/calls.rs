//! Call-site lowering for `HirExprKind::Call`.
//!
//! `HirCallTarget::Function` dispatches to the registered user
//! function. `HirCallTarget::Builtin` delegates to
//! [`super::builtins::lower_builtin_call`] (audit §9.1 Class 1).
//! Method, Constructor, Lambda, Import targets still return an
//! Internal error — they need runtime-function tables / type
//! layouts not yet plugged into the HIR codegen (C.HIR.10b+).

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirCallTarget, HirExpr, HirType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

pub(super) fn lower_call<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    target: &HirCallTarget,
    args: &[HirExpr],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match target {
        HirCallTarget::Function(id) => {
            let fn_val = *cg
                .functions
                .get(id.0 as usize)
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("FunctionId({}) not registered", id.0),
                })?;
            lower_llvm_call(cg, fn_val, args, result_ty)
        }
        HirCallTarget::Builtin(id) => super::builtins::lower_builtin_call(cg, *id, args),
        HirCallTarget::Method { class, method } => {
            // Resolve the concrete FunctionId via the class's method
            // table. The method table lives on `HirCodegen.method_tables`
            // (populated at compile start from `HirTypeDef::Class.methods`);
            // `MethodId.0` is the position in that vec.
            let methods = cg
                .method_tables
                .get(&class.0)
                .ok_or_else(|| CodegenError::Internal {
                    message: format!("method table for TypeId({}) missing", class.0),
                })?;
            let fn_id = *methods
                .get(method.0 as usize)
                .ok_or_else(|| CodegenError::Internal {
                    message: format!(
                        "MethodId({}) out of range on TypeId({}) (class has {} methods)",
                        method.0,
                        class.0,
                        methods.len(),
                    ),
                })?;
            let fn_val = *cg.functions.get(fn_id as usize).ok_or_else(|| {
                CodegenError::Internal {
                    message: format!(
                        "method target FunctionId({}) not registered",
                        fn_id
                    ),
                }
            })?;
            lower_llvm_call(cg, fn_val, args, result_ty)
        }
        HirCallTarget::Constructor(ty) => {
            // `Foo(args)` as a call expression — treat as
            // `new Foo(args)`: allocate, then let
            // `alloc_and_construct` invoke the ctor.
            super::mem::heap_alloc(cg, *ty, args)
        }
        HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => Err(CodegenError::Internal {
            message: format!(
                "hir_codegen: call target not yet implemented: {:?}",
                std::mem::discriminant(target)
            ),
        }),
    }
}

fn lower_llvm_call<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    fn_val: inkwell::values::FunctionValue<'ctx>,
    args: &[HirExpr],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let mut lowered: Vec<BasicMetadataValueEnum<'ctx>> = Vec::with_capacity(args.len());
    for a in args {
        lowered.push(super::expr::lower(cg, a)?.into());
    }
    let site = cg
        .builder
        .build_call(fn_val, &lowered, "call")
        .map_err(llvm_err)?;
    match site.try_as_basic_value().left() {
        Some(v) => Ok(v),
        // Callee returned void — produce a unit placeholder so the
        // surrounding expression still has a value.
        None => Ok(cg
            .context
            .i8_type()
            .const_zero()
            .into()),
    }
    .map(|v| {
        // Ensure `result_ty` doesn't need adjustment — HIR carries
        // the expected type, LLVM returns whatever the callee's
        // LLVM signature produced. For a well-formed HIR the two
        // match; a mismatch is a sema bug, not a runtime failure.
        let _ = result_ty;
        v
    })
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int_lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn mk(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn main_calls_helper_via_function_id() {
        // fn helper() : i32 { return 42; }
        // fn main() : i32 { return helper(); }
        let helper = mk(
            "helper",
            HirType::I32,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int_lit(42))),
                Span::dummy(),
            )],
        );
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
            },
        );
        let main = mk(
            "main",
            HirType::I32,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(call)),
                Span::dummy(),
            )],
        );
        let mut hir = HirProgram::new();
        hir.push_function(helper);
        hir.push_function(main);

        let ctx = Context::create();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
