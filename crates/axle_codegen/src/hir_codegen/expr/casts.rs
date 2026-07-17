//! HIR `Cast` expression lowering.
//!
//! The `CastKind` carried by the HIR tells us exactly which LLVM
//! instruction to emit — sema already classified the (source,
//! target) pair.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::labels;
use axle_codegen_kernel::{
    expect_float, expect_float_type, expect_int, expect_int_type, get_or_declare_fn,
};
use axle_hir::{CastKind, HirExpr, HirType, ScalarSignedness};
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    to: &HirType,
    kind: CastKind,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = cg.lower_expr(expr)?;
    let target_ty = cg.mcg.type_mapper.map(to)?;
    match kind {
        // The source signedness (sema stamp) picks `zext` vs `sext` on
        // the widening; every current scalar is signed, so the `sext`
        // path is taken today. Truncation is signedness-invariant.
        CastKind::IntWidening => int_widen(cg, v, target_ty, signedness),
        CastKind::IntTruncation => width_match(cg, v, target_ty),
        CastKind::IntToFloat => sitofp(cg, v, target_ty),
        CastKind::FloatToInt => fptosi(cg, v, target_ty),
        CastKind::FloatWidening => fpext(cg, v, target_ty),
        CastKind::FloatTruncation => fptrunc(cg, v, target_ty),
        CastKind::Reinterpret => reinterpret(cg, v, target_ty),
        // `enum → int` — unwrap the single-field `{ tag }` wrapper to its
        // discriminant, then reconcile the tag width with the target int.
        CastKind::EnumToInt => {
            let tag = crate::hir_codegen::aggregates::unwrap_enum_tag(cg, v)?;
            cg.match_int_width(
                expect_int(tag, "unwrapped enum tag is an integer discriminant")?,
                expect_int_type(target_ty, "EnumToInt cast target is an integer type")?,
            )
            .map(Into::into)
        }
        // Upcast (child → parent) is a no-op since the child's LLVM
        // struct layout is a prefix of the parent's by construction.
        CastKind::Upcast => Ok(v),
        // Downcast (parent → child) needs a runtime type check.
        // Until RTTI lowering lands (TypeId tag slot per object +
        // tag-equality check + ClassCastException throw), refuse
        // the cast at codegen time so user programs don't silently
        // return garbage through a mismatched layout.
        CastKind::Downcast => Err(unsupported(msg::DOWNCAST_NEEDS_RTTI)),
        // `T → T | null` widening at a call boundary — lift the value
        // into the nullable representation the parameter declares.
        CastKind::NullableWrap => crate::hir_codegen::nullable::coerce_nullable_boundary(cg, to, v),
        // `T | null → T` after a proven-non-null narrowing — extract the
        // payload from the tagged struct; a pointer-shaped nullable is
        // already its payload, so it passes through.
        CastKind::NullableUnwrap => match v {
            BasicValueEnum::StructValue(_) => crate::hir_codegen::nullable::extract_value(cg, v),
            other => Ok(other),
        },
    }
}

/// Widen an integer whose source signedness is the sema stamp. A signed
/// source routes through the shared [`ProgramCodegen::match_int_width`]
/// (`i1 → zext`, else `sext`, defensive `trunc`/identity), the path every
/// current scalar takes. An unsigned source zero-extends, so the two
/// forms differ only the day an unsigned scalar type appears — the fact
/// is read here off the stamp, never re-derived from the value width.
fn int_widen<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if signedness.is_signed() {
        return width_match(cg, v, target_ty);
    }
    let iv = expect_int(v, "IntWidening cast source lowers to an integer")?;
    let target = expect_int_type(target_ty, "IntWidening cast target is an integer type")?;
    let got = iv.get_type().get_bit_width();
    let want = target.get_bit_width();
    if got == want {
        Ok(iv.into())
    } else if got < want {
        Ok(cg.ir().int_z_extend(iv, target, labels::LL_ZEXT)?.into())
    } else {
        Ok(cg.ir().int_truncate(iv, target, labels::LL_TRUNC)?.into())
    }
}

/// Reconcile an int value's width against `target_ty` via the single
/// [`ProgramCodegen::match_int_width`] helper. `IntTruncation` routes
/// here, as does the signed arm of [`int_widen`]: the helper picks `zext`
/// (i1) / `sext` (wider) / `trunc` (narrower) / identity (equal) from the
/// runtime width pair, so a sema mis-classification (e.g. an
/// `IntTruncation` stamped on an equal-width pair) degrades to a
/// defensive identity rather than a raw `build_int_truncate`
/// LLVM-verifier crash.
fn width_match<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    cg.match_int_width(
        expect_int(
            v,
            "width_match reconciles an integer value against the target int width",
        )?,
        expect_int_type(target_ty, "int-width cast target is an integer type")?,
    )
    .map(Into::into)
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Reconcile `iv`'s width with `target`: identity when equal,
    /// `trunc` when wider, `zext` for `i1` (so `true` lands as `1`,
    /// not `-1`), `sext` for every other narrower int. This is the
    /// single int-width reconciliation point in codegen — the
    /// `IntWidening` / `IntTruncation` cast lowering and the
    /// `EnumToInt` tag reconciliation both route through it, so the
    /// "i1 zext, else sext, wider trunc" rule has one home. Total on
    /// Axle's type system because every scalar integer is signed and
    /// only `i1` zero-extends; a new unsigned scalar would have to
    /// touch this site.
    pub(in crate::hir_codegen) fn match_int_width(
        &self,
        iv: inkwell::values::IntValue<'ctx>,
        target: inkwell::types::IntType<'ctx>,
    ) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
        let got = iv.get_type().get_bit_width();
        let want = target.get_bit_width();
        if got == want {
            return Ok(iv);
        }
        if got < want {
            if got == 1 {
                Ok(self.ir().int_z_extend(iv, target, labels::LL_ZEXT)?)
            } else {
                Ok(self.ir().int_s_extend(iv, target, labels::LL_SEXT)?)
            }
        } else {
            Ok(self.ir().int_truncate(iv, target, labels::LL_TRUNC)?)
        }
    }
}

/// Signed int → float.
fn sitofp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .signed_int_to_float(
            expect_int(v, "IntToFloat cast source lowers to an integer")?,
            expect_float_type(target_ty, "IntToFloat cast target is a float type")?,
            labels::LL_SITOFP,
        )?
        .into())
}

/// Float → signed int via the **saturating** intrinsic
/// `@llvm.fptosi.sat.iN.fM`: out-of-range inputs clamp to the target
/// int bounds and NaN maps to `0`, so the conversion is total (never
/// poison). This is the single sanctioned float→int path — surface
/// `as` is rejected in sema (`coerce::type_ops::cast`), so every call
/// reaching here originates from a stdlib conversion (`Math::round`,
/// `Math::truncToInt` / `floorToInt` / `ceilToInt`).
fn fptosi<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let fv = expect_float(v, "FloatToInt cast source lowers to a float")?;
    let int_ty = expect_int_type(target_ty, "FloatToInt cast target is an integer type")?;
    let float_bits = if fv.get_type() == cg.context.f32_type() {
        32
    } else if fv.get_type() == cg.context.f64_type() {
        64
    } else {
        // Axle has only `f32` / `f64`; any other float reaching here is
        // a sema/type-mapper bug, not a user error — fail loud.
        return Err(internal_err(msg::FPTOSI_SAT_UNKNOWN_FLOAT_WIDTH));
    };
    let name = labels::ll_fptosi_sat_intrinsic(int_ty.get_bit_width(), float_bits);
    let fty = int_ty.fn_type(&[fv.get_type().into()], false);
    let func = get_or_declare_fn(&cg.mcg.module, &name, fty)?;
    let call = cg.ir().call(func, &[fv.into()], labels::LL_FPTOSI_SAT)?;
    llvm_helpers::call_site_basic(call).ok_or_else(|| internal_err(msg::FPTOSI_SAT_NO_VALUE))
}

/// `f32 → f64` — float widening.
fn fpext<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .float_ext(
            expect_float(v, "FloatWidening cast source lowers to a float")?,
            expect_float_type(target_ty, "FloatWidening cast target is a float type")?,
            labels::LL_FPEXT,
        )?
        .into())
}

/// `f64 → f32` — float truncation.
fn fptrunc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .float_trunc(
            expect_float(v, "FloatTruncation cast source lowers to a float")?,
            expect_float_type(target_ty, "FloatTruncation cast target is a float type")?,
            labels::LL_FPTRUNC,
        )?
        .into())
}

/// Same-category reinterpret — same-width int→int / float→float
/// becomes a `bitcast`; pointer→pointer is a no-op since opaque
/// pointers are typeless. Cross-category is a sema bug surfaced
/// via [`msg::reinterpret_type_mismatch`].
fn reinterpret<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match (v, target_ty) {
        (BasicValueEnum::IntValue(iv), inkwell::types::BasicTypeEnum::IntType(it)) => {
            // LLVM `bitcast` requires equal bit widths — sema's
            // CastKind classifier guarantees that for `Reinterpret`,
            // but a regression there would surface here as a
            // cryptic LLVM verifier failure. Catch it loudly.
            debug_assert_eq!(
                iv.get_type().get_bit_width(),
                it.get_bit_width(),
                "Reinterpret int cast requires equal bit widths"
            );
            Ok(cg.ir().bit_cast(v, target_ty, labels::LL_BITCAST)?)
        }
        (BasicValueEnum::FloatValue(_), inkwell::types::BasicTypeEnum::FloatType(_)) => {
            Ok(cg.ir().bit_cast(v, target_ty, labels::LL_BITCAST)?)
        }
        (BasicValueEnum::PointerValue(_), inkwell::types::BasicTypeEnum::PointerType(_)) => Ok(v),
        // `ptr → i64` — LLVM `ptrtoint`. Used by user-side `unsafe`
        // code doing explicit pointer arith (`(p as i64 + i*4) as ptr<T>`).
        (BasicValueEnum::PointerValue(p), inkwell::types::BasicTypeEnum::IntType(it)) => {
            Ok(cg.ir().ptr_to_int(p, it, labels::LL_PTR_TO_INT)?.into())
        }
        // `i64 → ptr` — LLVM `inttoptr`. Other half of the same
        // pointer-arith roundtrip.
        (BasicValueEnum::IntValue(iv), inkwell::types::BasicTypeEnum::PointerType(pt)) => {
            Ok(cg.ir().int_to_ptr(iv, pt, labels::LL_INT_TO_PTR)?.into())
        }
        (got, expected) => Err(internal_err(msg::reinterpret_type_mismatch(got, expected))),
    }
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::expr::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        CastKind, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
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
                signedness: axle_hir::ScalarSignedness::default(),
                expr: Box::new(src),
                to: HirType::I32,
                kind: CastKind::Downcast,
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let result = compile_hir_to_module(&hir, &ctx, "t");
        let errs = result.expect_err("downcast should bail out of codegen");
        // Assert against the structured `Unsupported` variant +
        // its `feature` payload rather than a `format!("{:?}", e)`
        // round-trip. Decouples the test from the Debug representation
        // — adding fields to the enum cannot silently regress the
        // assertion.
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
                signedness: axle_hir::ScalarSignedness::default(),
                expr: Box::new(src),
                to: HirType::I64,
                kind: CastKind::IntWidening,
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    /// `CastKind::NullableWrap` lifts a value-primitive into the tagged
    /// `{ i1, T }` nullable struct: a function returning `i32 | null`
    /// whose body wraps a bare `i32` must verify (the struct φ / return
    /// slot agree with the wrapped value).
    #[test]
    fn nullable_wrap_lifts_value_primitive() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let nullable_i32 = HirType::Nullable(Box::new(HirType::I32));
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            nullable_i32.clone(),
            HirExprKind::Cast(axle_hir::HirCastExpr {
                signedness: axle_hir::ScalarSignedness::default(),
                expr: Box::new(src),
                to: nullable_i32.clone(),
                kind: CastKind::NullableWrap,
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: nullable_i32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn f64_to_f32_emits_fptrunc() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::FloatLiteral(1.5),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                signedness: axle_hir::ScalarSignedness::default(),
                expr: Box::new(src),
                to: HirType::F32,
                kind: CastKind::FloatTruncation,
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::F32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    /// `IntTruncation` routes through `width_match` → `match_int_width`,
    /// which on a wider→narrower pair emits `trunc`. Exercises the
    /// defensive shared path (the previous `build_int_truncate`-raw
    /// lowering had no identity / mis-classification guard).
    #[test]
    fn i64_to_i32_emits_trunc() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(42),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                signedness: axle_hir::ScalarSignedness::default(),
                expr: Box::new(src),
                to: HirType::I32,
                kind: CastKind::IntTruncation,
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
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
