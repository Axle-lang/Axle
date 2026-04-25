//! HIR `Cast` expression lowering.
//!
//! The `CastKind` carried by the HIR tells us exactly which LLVM
//! instruction to emit — sema already classified the (source,
//! target) pair.

use super::HirCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_hir::{CastKind, HirExpr, HirType};
use inkwell::values::BasicValueEnum;

pub(super) fn lower<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    to: &HirType,
    kind: CastKind,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(expr)?;
    let target_ty = cg.type_mapper.map(to)?;
    let b = &cg.builder;
    let out: BasicValueEnum<'ctx> = match kind {
        CastKind::IntWidening => b
            .build_int_s_extend(
                v.into_int_value(),
                target_ty.into_int_type(),
                labels::LL_SEXT,
            )?
            .into(),
        CastKind::IntTruncation => b
            .build_int_truncate(
                v.into_int_value(),
                target_ty.into_int_type(),
                labels::LL_TRUNC,
            )?
            .into(),
        CastKind::IntToFloat => b
            .build_signed_int_to_float(
                v.into_int_value(),
                target_ty.into_float_type(),
                labels::LL_SITOFP,
            )?
            .into(),
        CastKind::FloatToInt => b
            .build_float_to_signed_int(
                v.into_float_value(),
                target_ty.into_int_type(),
                labels::LL_FPTOSI,
            )?
            .into(),
        CastKind::FloatWidening => b
            .build_float_ext(
                v.into_float_value(),
                target_ty.into_float_type(),
                labels::LL_FPEXT,
            )?
            .into(),
        // Reinterpret and up/downcast boil down to a bitcast for
        // same-width values or a pass-through for pointers — LLVM
        // pointers are typeless since opaque pointers, so a
        // pointer-to-pointer cast is a no-op. For numeric
        // reinterpret we bitcast explicitly.
        //
        // ★ KEY FIX (P-38, AXLE_REARCHITECTURE.md §6.3 / F-38):
        // any other shape is a sema bug. Surface it loudly via an
        // internal error rather than returning the operand verbatim,
        // which would either fail LLVM verification or — worse —
        // produce silently-undefined IR.
        CastKind::Reinterpret => match (v, target_ty) {
            (BasicValueEnum::IntValue(_), inkwell::types::BasicTypeEnum::IntType(_))
            | (BasicValueEnum::FloatValue(_), inkwell::types::BasicTypeEnum::FloatType(_)) => {
                b.build_bit_cast(v, target_ty, labels::LL_BITCAST)?
            }
            (
                BasicValueEnum::PointerValue(_),
                inkwell::types::BasicTypeEnum::PointerType(_),
            ) => v,
            (got, expected) => {
                return Err(internal_err(msg::reinterpret_type_mismatch(got, expected)));
            }
        },
        // Upcast (child → parent) is a no-op since by construction the
        // child's LLVM struct layout is a prefix of the parent's, so
        // the pointer is already a valid parent pointer.
        CastKind::Upcast => v,
        // Downcast (parent → child) needs a runtime type check.
        // Until RTTI lowering lands (TypeId tag slot per object +
        // tag-equality check + ClassCastException throw), refuse
        // the cast at codegen time so user programs don't silently
        // return garbage through a mismatched layout.
        CastKind::Downcast => return Err(unsupported(msg::DOWNCAST_NEEDS_RTTI)),
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        CastKind, FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram,
        HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    /// `CastKind::Downcast` must refuse to lower. Sema's classifier
    /// today maps User→User to Reinterpret (so this path isn't
    /// reachable from Axle source yet), but the
    /// HIR variant exists with the documented "runtime check required"
    /// contract. If sema ever starts emitting `Downcast` directly, we
    /// want codegen to fail loudly rather than emit a no-op. Keep the
    /// guard tested here so a future sema refactor can't silently
    /// regress it.
    #[test]
    fn downcast_is_rejected_as_unsupported() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(src),
                to: HirType::I32,
                kind: CastKind::Downcast,
            }),
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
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
        let result = compile_hir_to_module(&hir, &ctx, "t");
        let errs = result.expect_err("downcast should bail out of codegen");
        // F-30: assert against the structured `Unsupported` variant +
        // its `feature` payload rather than a `format!("{:?}", e)`
        // round-trip. Decouples the test from the Debug representation
        // — adding fields to the enum can no longer silently regress
        // the assertion.
        assert!(
            errs.iter().any(|e| matches!(
                e,
                crate::error::CodegenError::Unsupported { feature } if feature.contains("downcast")
            )),
            "errors should be an Unsupported variant mentioning downcast: {:?}",
            errs
        );
    }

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
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(src),
                to: HirType::I64,
                kind: CastKind::IntWidening,
            }),
        );
        let f = HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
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
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }
}
