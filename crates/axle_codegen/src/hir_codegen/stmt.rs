//! HIR statement lowering.
//!
//! C.HIR.1 scope: `Return(None|Some)` + `Expression(...)` +
//! `VariableDecl`. Bigger control-flow shapes land in later
//! commits.

use super::expr;
use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{HirBlock, HirStmt, HirStmtKind};

pub(super) fn lower_block<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    block: &HirBlock,
) -> Result<(), CodegenError> {
    for stmt in &block.stmts {
        lower(cg, stmt)?;
        if current_block_is_terminated(cg) {
            // Further statements are dead code — the HIR may still
            // carry them, but LLVM requires a fresh block before
            // more instructions can be emitted.
            return Ok(());
        }
    }
    // Trailing expression (invariant I11). We evaluate it for its
    // side effects and leave its value on the stack for the caller
    // to consume. Caller (function emit) decides whether to return
    // it.
    if let Some(result) = &block.result {
        expr::lower(cg, result)?;
    }
    Ok(())
}

pub(super) fn lower<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    stmt: &HirStmt,
) -> Result<(), CodegenError> {
    match &stmt.kind {
        HirStmtKind::Return(opt) => lower_return(cg, opt.as_ref()),
        HirStmtKind::Expression(e) => {
            expr::lower(cg, e)?;
            Ok(())
        }
        HirStmtKind::VariableDecl {
            local,
            name,
            ty,
            init,
            ..
        } => lower_variable_decl(cg, local.0, name, ty, init.as_ref()),

        _ => Err(CodegenError::Internal {
            message: format!(
                "hir_codegen: statement variant not yet implemented ({:?})",
                std::mem::discriminant(&stmt.kind)
            ),
        }),
    }
}

fn lower_return<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    value: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    match value {
        Some(e) => {
            let v = expr::lower(cg, e)?;
            cg.builder
                .build_return(Some(&v))
                .map_err(|e| CodegenError::LlvmError {
                    message: e.to_string(),
                })?;
        }
        None => {
            cg.builder
                .build_return(None)
                .map_err(|e| CodegenError::LlvmError {
                    message: e.to_string(),
                })?;
        }
    }
    Ok(())
}

fn lower_variable_decl<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    local_id: u32,
    name: &str,
    ty: &axle_hir::HirType,
    init: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.type_mapper.map(ty)?;
    let alloca = cg
        .builder
        .build_alloca(llvm_ty, name)
        .map_err(|e| CodegenError::LlvmError {
            message: e.to_string(),
        })?;
    if let Some(init_expr) = init {
        let v = expr::lower(cg, init_expr)?;
        cg.builder
            .build_store(alloca, v)
            .map_err(|e| CodegenError::LlvmError {
                message: e.to_string(),
            })?;
    }
    cg.locals.insert(local_id, alloca);
    Ok(())
}

fn current_block_is_terminated<'ctx>(cg: &HirCodegen<'ctx>) -> bool {
    cg.builder
        .get_insert_block()
        .and_then(|b| b.get_terminator())
        .is_some()
}
