//! HIR `Cast` expression lowering.
//!
//! The `CastKind` carried by the HIR tells us exactly which LLVM
//! instruction to emit — sema already classified the (source,
//! target) pair.

use super::HirCodegen;
use crate::error::CodegenError;
use axle_hir::{CastKind, HirExpr, HirType};
use inkwell::values::BasicValueEnum;

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

pub(super) fn lower<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    expr: &HirExpr,
    to: &HirType,
    kind: CastKind,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = super::expr::lower(cg, expr)?;
    let target_ty = cg.type_mapper.map(to)?;
    let b = &cg.builder;
    let out: BasicValueEnum<'ctx> = match kind {
        CastKind::IntWidening => b
            .build_int_s_extend(v.into_int_value(), target_ty.into_int_type(), "sext")
            .map_err(llvm_err)?
            .into(),
        CastKind::IntTruncation => b
            .build_int_truncate(v.into_int_value(), target_ty.into_int_type(), "trunc")
            .map_err(llvm_err)?
            .into(),
        CastKind::IntToFloat => b
            .build_signed_int_to_float(v.into_int_value(), target_ty.into_float_type(), "sitofp")
            .map_err(llvm_err)?
            .into(),
        CastKind::FloatToInt => b
            .build_float_to_signed_int(v.into_float_value(), target_ty.into_int_type(), "fptosi")
            .map_err(llvm_err)?
            .into(),
        CastKind::FloatWidening => b
            .build_float_ext(v.into_float_value(), target_ty.into_float_type(), "fpext")
            .map_err(llvm_err)?
            .into(),
        // Reinterpret and up/downcast boil down to a bitcast for
        // same-width values or a pass-through for pointers — LLVM
        // pointers are typeless since opaque pointers, so a
        // pointer-to-pointer cast is a no-op. For numeric
        // reinterpret we bitcast explicitly.
        CastKind::Reinterpret => match (v, target_ty) {
            (BasicValueEnum::IntValue(_), inkwell::types::BasicTypeEnum::IntType(_))
            | (BasicValueEnum::FloatValue(_), inkwell::types::BasicTypeEnum::FloatType(_)) => b
                .build_bit_cast(v, target_ty, "bitcast")
                .map_err(llvm_err)?,
            _ => v,
        },
        CastKind::Upcast | CastKind::Downcast => v,
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::Span;
    use axle_hir::{
        CastKind, FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
        HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    #[test]
    fn i32_to_i64_emits_sext() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast {
                expr: Box::new(src),
                to: HirType::I64,
                kind: CastKind::IntWidening,
            },
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(cast)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t").unwrap().verify().unwrap();
    }
}
