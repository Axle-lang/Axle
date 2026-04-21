//! HIR function declaration and body emission.
//!
//! Pass layout:
//!   - [`declare`] registers the LLVM function (signature only),
//!     once per `HirFunction` in `HirProgram.functions`.
//!   - [`emit_body`] positions the builder at the function's entry
//!     block and lowers the body.
//!
//! C.HIR.0 only: bodies are stub terminators — `ret i32 0` for
//! `main`, `ret void` for a `Unit` return, `ret <zero-of-T>` for
//! anything else. Real body lowering lands in C.HIR.1.

use super::stmt;
use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{naming, HirFunction, HirParameter, HirType};

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `FunctionValue` in `HirCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
pub(super) fn declare<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = effective_return_type(f);
    let param_types: Vec<HirType> = f.params.iter().map(|p| p.ty.clone()).collect();
    let fn_ty = cg.type_mapper.function_type(&effective_return, &param_types)?;
    let llvm_fn = cg.module.add_function(&f.name, fn_ty, None);
    cg.functions.push(llvm_fn);
    Ok(())
}

/// Emit the body of the `index`-th function. Walks `f.body.stmts`,
/// handles the trailing `result` expression (invariant I11), and
/// inserts a fallback terminator when the body doesn't explicitly
/// return.
pub(super) fn emit_body<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    index: usize,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let llvm_fn = cg.functions[index];
    let entry = cg.context.append_basic_block(llvm_fn, "entry");
    cg.builder.position_at_end(entry);

    // Reset per-function state.
    cg.locals.clear();
    cg.params.clear();
    // Track the `self` param id for methods so `this_expr` doesn't
    // need to hardcode ParamId(0) (audit §7.5).
    cg.current_this = f.params
        .first()
        .filter(|p| p.name == naming::SELF_PARAM_NAME)
        .map(|p| p.id.0);

    bind_parameters(cg, llvm_fn, &f.params)?;

    // Lower the body.
    stmt::lower_block(cg, &f.body)?;

    // Insert a fallback terminator if the body didn't branch/return.
    if current_block_is_terminated(cg) {
        return Ok(());
    }
    let effective_return = effective_return_type(f);
    emit_default_return(cg, &effective_return)?;
    Ok(())
}

fn bind_parameters<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let llvm_ty = cg.type_mapper.map(&p.ty)?;
        let alloca = cg
            .builder
            .build_alloca(llvm_ty, &p.name)
            .map_err(|e| CodegenError::LlvmError {
                message: e.to_string(),
            })?;
        let incoming = llvm_fn.get_nth_param(i as u32).ok_or_else(|| {
            CodegenError::Internal {
                message: format!("param index {} missing on LLVM function", i),
            }
        })?;
        cg.builder
            .build_store(alloca, incoming)
            .map_err(|e| CodegenError::LlvmError {
                message: e.to_string(),
            })?;
        cg.params.insert(p.id.0, alloca);
    }
    Ok(())
}

fn current_block_is_terminated<'ctx>(cg: &HirCodegen<'ctx>) -> bool {
    cg.builder
        .get_insert_block()
        .and_then(|b| b.get_terminator())
        .is_some()
}

/// `fn main : void` / `: inferred` is promoted to `int main()` so
/// the C runtime sees a well-formed entry point. All other
/// signatures pass through.
pub(super) fn effective_return_type(f: &HirFunction) -> HirType {
    if f.name == "main" && matches!(f.return_type, HirType::Unit) {
        HirType::I32
    } else {
        f.return_type.clone()
    }
}

fn emit_default_return<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    ret: &HirType,
) -> Result<(), CodegenError> {
    use inkwell::types::BasicTypeEnum;
    use inkwell::values::BasicValue;
    match ret {
        HirType::Unit => {
            cg.builder.build_return(None).map_err(to_err)?;
        }
        other => {
            let ty = cg.type_mapper.map(other)?;
            let zero: inkwell::values::BasicValueEnum = match ty {
                BasicTypeEnum::IntType(it) => it.const_zero().as_basic_value_enum(),
                BasicTypeEnum::FloatType(ft) => ft.const_zero().as_basic_value_enum(),
                BasicTypeEnum::PointerType(pt) => pt.const_null().as_basic_value_enum(),
                BasicTypeEnum::ArrayType(at) => at.const_zero().as_basic_value_enum(),
                BasicTypeEnum::StructType(st) => st.const_zero().as_basic_value_enum(),
                BasicTypeEnum::VectorType(vt) => vt.const_zero().as_basic_value_enum(),
            };
            cg.builder.build_return(Some(&zero)).map_err(to_err)?;
        }
    }
    Ok(())
}

fn to_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{HirBlock, HirFunction, HirProgram, HirType};
    use inkwell::context::Context;

    fn bare_fn(name: &str, ret: HirType) -> HirFunction {
        HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: name.to_string(),
            params: vec![],
            return_type: ret,
            body: HirBlock::empty(Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    #[test]
    fn empty_main_compiles_and_verifies() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("main", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let main = module.get_function("main").expect("main defined");
        // main was promoted to i32 at the LLVM type level.
        assert!(main.get_type().get_return_type().is_some());
    }

    #[test]
    fn i32_returning_function_emits_ret_zero() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("answer", HirType::I32));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        assert!(module.get_function("answer").is_some());
    }

    #[test]
    fn void_function_returns_void() {
        let ctx = Context::create();
        let mut hir = HirProgram::new();
        hir.push_function(bare_fn("noop", HirType::Unit));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        let noop = module.get_function("noop").expect("noop defined");
        // Non-main + Unit return stays void.
        assert!(noop.get_type().get_return_type().is_none());
    }

    // -- C.HIR.1 — exercising expression + statement lowering. --

    use axle_hir::{HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind};

    fn fn_with_body(name: &str, ret: HirType, body: HirBlock) -> HirFunction {
        HirFunction {
            id: axle_hir::FunctionId::new(0),
            name: name.to_string(),
            params: vec![],
            return_type: ret,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    fn int_literal(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    #[test]
    fn main_returning_42_produces_valid_ir() {
        let ctx = Context::create();
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int_literal(42))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_body("main", HirType::I32, body));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }

    #[test]
    fn let_and_load_roundtrip_compiles() {
        // fn f() : i32 { let x : i32 = 7; return x; }
        let ctx = Context::create();
        let local = axle_hir::LocalId::new(0);
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::VariableDecl {
                    local,
                    name: "x".into(),
                    ty: HirType::I32,
                    init: Some(int_literal(7)),
                    mutability: axle_ast::Mutability::Mutable,
                },
                Span::dummy(),
            ),
            HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(1),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
                Span::dummy(),
            ),
        ];
        let body = HirBlock::new(stmts, Span::dummy());
        let mut hir = HirProgram::new();
        hir.push_function(fn_with_body("f", HirType::I32, body));
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }

    #[test]
    fn param_passthrough_compiles() {
        // fn id(x: i32) : i32 { return x; }
        let ctx = Context::create();
        let param_id = axle_hir::ParamId::new(0);
        let param = axle_hir::HirParameter {
            id: param_id,
            name: "x".into(),
            ty: HirType::I32,
            ownership: axle_ast::OwnershipKind::default(),
            span: Span::dummy(),
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Param(param_id),
                ))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut f = fn_with_body("id", HirType::I32, body);
        f.params = vec![param];
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
    }
}
