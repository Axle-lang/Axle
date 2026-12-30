//! HIR `Cast` expression lowering.
//!
//! The [`CastKind`] carried by the HIR names the LLVM instruction to emit; sema
//! already classified the (source, target) pair.

use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::ScalarSignedness;
use axle_hir_core::verdict::NarrowingFit;

use axle_hir::expr::HirCastExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::Repr;
use axle_codegen_llvm_kernel::widths::IntWrapFlags;
use axle_codegen_llvm_kernel::{downcast, module};

use super::narrow_convert;
use super::narrow_guard::{checked_narrow, NarrowTypes};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use crate::{aggregates, nullable};

/// A value being converted: what is converted, to which LLVM type, and the
/// sema-stamped signedness that picks the instruction.
#[derive(Clone, Copy)]
pub(super) struct Conversion<'ctx> {
    pub(super) value: Value<'ctx>,
    pub(super) target: Repr<'ctx>,
    pub(super) signedness: ScalarSignedness,
}

/// Lowers a `Cast` by the sema-stamped [`CastKind`].
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    c: &HirCastExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let (expr, to, kind, signedness) = (&c.expr, &c.to, c.kind, c.signedness);
    let v = cg.lower_expr(expr)?;
    let target_ty = cg.mcg.type_mapper.map(to)?;
    let conversion = Conversion {
        value: v,
        target: target_ty,
        signedness,
    };
    match kind {
        // The stamped source signedness picks `zext` vs `sext`, which keeps a
        // `u8` from arriving negative. Truncation is signedness-invariant.
        CastKind::IntWidening => width_match(cg, conversion),
        CastKind::IntTruncation => truncate_int(cg, conversion, c.narrowing_fit.value),

        // The same conversion, with the claim it carries checked.
        CastKind::CheckedIntNarrowing => {
            let types = NarrowTypes {
                from: &c.expr.ty,
                to,
            };
            checked_narrow(cg, conversion, types)
        }

        // `T::from(x)` and `T::clamp(x)`: the conversions that neither trap nor wrap.
        CastKind::FallibleIntNarrowing => narrow_convert::fallible_int_narrow(cg, conversion, c),
        CastKind::SaturatingIntNarrowing => {
            narrow_convert::saturating_int_narrow(cg, conversion, c)
        }
        CastKind::FallibleFloatToInt => narrow_convert::fallible_float_to_int(cg, conversion, c),
        CastKind::FallibleCodepoint => narrow_convert::fallible_codepoint(cg, conversion, c),
        CastKind::IntToFloat => int_to_float(cg, conversion),
        CastKind::FloatToInt => float_to_int(cg, conversion),
        CastKind::FloatWidening => fpext(cg, v, target_ty),
        CastKind::FloatTruncation => fptrunc(cg, v, target_ty),
        CastKind::Reinterpret => reinterpret(cg, v, target_ty),

        // `ptr → extern "C" (…) => R`: both sides are one opaque LLVM pointer.
        // The cast exists for the type change and the `unsafe` gate.
        CastKind::PtrToFn => Ok(v),

        // `enum → int`: unwrap the single-field `{ tag }` wrapper, then
        // reconcile the tag width with the target int.
        CastKind::EnumToInt => {
            let tag = aggregates::unwrap_enum_tag(cg, v)?;
            cg.match_int_width(
                downcast::expect_int(tag, msg::UNWRAPPED_ENUM_TAG_IS_AN_INTEGER_DISCRIMINANT)?,
                downcast::expect_int_type(
                    target_ty,
                    msg::ENUM_TO_INT_CAST_TARGET_IS_AN_INTEGER_TYPE,
                )?,
                // For an enum operand the stamp is its **backing** type's rule
                // (`enum E as u8` widens with `zext`, `enum E as i8` with `sext`);
                // `User(id)`'s own default would sign-extend `E::B = 200`.
                signedness,
            )
            .map(Into::into)
        }

        // The child's LLVM struct layout is a prefix of the parent's by
        // construction.
        CastKind::Upcast => Ok(v),

        // A downcast needs a runtime type check (TypeId tag slot, tag-equality
        // check, ClassCastException); refusing it keeps a mismatched layout from
        // silently returning garbage.
        CastKind::Downcast => Err(unsupported(msg::DOWNCAST_NEEDS_RTTI)),

        // `T → T | null` at a call boundary: lifts the value into the nullable
        // representation the parameter declares.
        CastKind::NullableWrap => nullable::lift_into_slot(cg, to, &c.expr.ty, v),

        // `T | null → T` after a proven-non-null narrowing: extracts the payload
        // of a tagged struct; a pointer-shaped nullable is already its payload.
        CastKind::NullableUnwrap => match v.as_struct() {
            Some(_) => nullable::extract_value(cg, v),
            None => Ok(v),
        },
        CastKind::SharedArrayPayload => shared_array_payload(cg, v),
        CastKind::SharedPayload => Ok(v),
    }
}

/// The elements of a `Shared<T[]>`: its handle addresses the array's
/// `[capacity | length]` header, so the array's own pointer is the handle
/// advanced past it, with the length one word before.
fn shared_array_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = downcast::expect_ptr(handle, msg::SHARED_ARRAY_HANDLE_IS_A_POINTER)?;
    // SAFETY: a `Shared<T[]>` handle addresses its array's header, which sits
    // in front of the payload within one allocation.
    let payload = unsafe {
        cg.ir()
            .payload_past_header(handle, ARRAY_HEADER_SIZE, labels::LL_SHARED_ARRAY_PAYLOAD)
    }?;
    Ok(payload.into())
}

/// Narrows an integer to the target type, carrying `nsw` when sema proved the
/// operand fits it.
///
/// The flag is the witness for what remains after sema's `narrowing_roundtrip`
/// has removed the pairs it finds in the tree; a pair LLVM assembles by inlining
/// a narrow API is not folded from the flag.
///
/// A width needing no truncation (equal, or a widening reaching this arm) routes
/// to [`width_match`]: there is nothing to flag, and the flag on a `sext` would
/// sit on the wrong opcode.
fn truncate_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
    fit: NarrowingFit,
) -> Result<Value<'ctx>, CodegenError> {
    if fit != NarrowingFit::SignedValue {
        return width_match(cg, conversion);
    }
    let iv = downcast::expect_int(
        conversion.value,
        msg::INT_TRUNCATION_CAST_SOURCE_LOWERS_TO_AN_INTEGER,
    )?;
    let target = downcast::expect_int_type(
        conversion.target,
        msg::INT_TRUNCATION_CAST_TARGET_IS_AN_INTEGER_TYPE,
    )?;
    if iv.bits() <= target.bits() {
        return width_match(cg, conversion);
    }
    Ok(cg
        .ir()
        .int_truncate_flags(iv, target, IntWrapFlags::NSW, labels::LL_TRUNC)?
        .into())
}

/// Reconciles an int value's width against the target through the single
/// [`ProgramCodegen::match_int_width`], where the `zext` / `sext` choice is made.
///
/// `IntWidening` and `IntTruncation` both route here: the helper takes the
/// extension from the stamped signedness and the direction from the width pair,
/// so a mis-classified `IntTruncation` on an equal-width pair degrades to an
/// identity rather than a verifier failure.
fn width_match<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    cg.match_int_width(
        downcast::expect_int(
            conversion.value,
            msg::WIDTH_MATCH_RECONCILES_AN_INTEGER_VALUE,
        )?,
        downcast::expect_int_type(
            conversion.target,
            msg::INT_WIDTH_CAST_TARGET_IS_AN_INTEGER_TYPE,
        )?,
        conversion.signedness,
    )
    .map(Into::into)
}

/// Int → float, `sitofp` or `uitofp` as the stamp says; they differ on exactly
/// the top half of the source's range (`u64(2^63)` is `9.22e18` unsigned and
/// `-9.22e18` signed).
fn int_to_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let iv = downcast::expect_int(
        conversion.value,
        msg::INT_TO_FLOAT_CAST_SOURCE_LOWERS_TO_AN_INTEGER,
    )?;
    let float_ty = downcast::expect_float_type(
        conversion.target,
        msg::INT_TO_FLOAT_CAST_TARGET_IS_A_FLOAT_TYPE,
    )?;
    // The signedness and its label travel together, so a branch cannot pick one
    // and forget the other.
    let (of, name) = match conversion.signedness {
        ScalarSignedness::Signed => (Signedness::Signed, labels::LL_SITOFP),
        ScalarSignedness::Unsigned => (Signedness::Unsigned, labels::LL_UITOFP),
    };
    Ok(cg.ir().int_to_float(iv, float_ty, of, name)?.into())
}

/// Float → int via the **saturating** intrinsic `@llvm.fptosi.sat.iN.fM` (or
/// `fptoui.sat`): out-of-range inputs clamp to the target bounds and NaN maps
/// to `0`, so the conversion is total, never poison.
///
/// That lets one spelling serve `x as i32` and the stdlib's named roundings
/// (`Math::round`, `truncToInt`, `floorToInt`, `ceilToInt`), which differ only
/// in how they round the *value* before it is made to fit.
pub(super) fn float_to_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let fv = downcast::expect_float(
        conversion.value,
        msg::FLOAT_TO_INT_CAST_SOURCE_LOWERS_TO_A_FLOAT,
    )?;
    let int_ty = downcast::expect_int_type(
        conversion.target,
        msg::FLOAT_TO_INT_CAST_TARGET_IS_AN_INTEGER_TYPE,
    )?;
    let float_bits = fv.repr().bits()?.bits();
    // The *target* signedness names the intrinsic: `fptoui.sat` clamps a negative
    // input to `0`, where `fptosi.sat` would clamp to `INT_MIN` and hand an
    // unsigned slot its largest value.
    let name = if conversion.signedness.is_signed() {
        labels::ll_fptosi_sat_intrinsic(int_ty.bits(), float_bits)
    } else {
        labels::ll_fptoui_sat_intrinsic(int_ty.bits(), float_bits)
    };

    let args = CallArgs::new().and(fv);
    let signature = args.fn_type(int_ty)?;
    let func = module::get_or_declare_fn(&cg.mcg.module, &name, signature)?;
    let call = cg.ir().call(func, &args, labels::LL_FPTOSI_SAT)?;
    cg.call_basic_value(call, msg::FPTOSI_SAT_NO_VALUE)
}

/// `f32 → f64` — float widening.
fn fpext<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .float_ext(
            downcast::expect_float(v, msg::FLOAT_WIDENING_CAST_SOURCE_LOWERS_TO_A_FLOAT)?,
            downcast::expect_float_type(
                target_ty,
                msg::FLOAT_WIDENING_CAST_TARGET_IS_A_FLOAT_TYPE,
            )?,
            labels::LL_FPEXT,
        )?
        .into())
}

/// `f64 → f32` — float truncation.
fn fptrunc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    Ok(cg
        .ir()
        .float_trunc(
            downcast::expect_float(v, msg::FLOAT_TRUNCATION_CAST_SOURCE_LOWERS_TO_A_FLOAT)?,
            downcast::expect_float_type(
                target_ty,
                msg::FLOAT_TRUNCATION_CAST_TARGET_IS_A_FLOAT_TYPE,
            )?,
            labels::LL_FPTRUNC,
        )?
        .into())
}

/// Same-category reinterpret: same-width int→int / float→float is a `bitcast`,
/// pointer→pointer a no-op since opaque pointers are typeless. Anything else is
/// a sema bug, reported via [`msg::reinterpret_type_mismatch`].
fn reinterpret<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    if let (Some(iv), Some(it)) = (v.as_int(), target_ty.as_int()) {
        // `bitcast` requires equal widths, which sema's classifier guarantees for
        // `Reinterpret`; the assert names a classifier regression instead of an
        // LLVM verifier failure.
        debug_assert_eq!(
            iv.bits(),
            it.bits(),
            "Reinterpret int cast requires equal bit widths"
        );
        return Ok(cg.ir().bit_cast(v, target_ty, labels::LL_BITCAST)?);
    }
    if v.as_float().is_some() && target_ty.as_float().is_some() {
        return Ok(cg.ir().bit_cast(v, target_ty, labels::LL_BITCAST)?);
    }
    if let Some(p) = v.as_pointer() {
        if target_ty.as_pointer().is_some() {
            return Ok(v);
        }

        // `ptrtoint`, for `unsafe` pointer arithmetic (`(p as i64 + i*4) as ptr<T>`).
        if let Some(it) = target_ty.as_int() {
            return Ok(cg.ir().ptr_to_int(p, it, labels::LL_PTR_TO_INT)?.into());
        }
    }

    // `inttoptr`, the other half of that roundtrip.
    if let (Some(iv), Some(pt)) = (v.as_int(), target_ty.as_pointer()) {
        return Ok(cg.ir().int_to_ptr(iv, pt, labels::LL_INT_TO_PTR)?.into());
    }
    Err(internal_err(msg::reinterpret_type_mismatch(
        v.repr(),
        target_ty,
    )))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::VariantIndex;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::NarrowingFit;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::expr::compile_hir_to_module;

    /// `CastKind::Downcast` must refuse to lower. Sema's classifier maps
    /// User→User to `Reinterpret`, so Axle source does not reach this path, but
    /// the variant carries the "runtime check required" contract and must fail
    /// loudly rather than emit a no-op.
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
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(src),
                to: HirType::I32,
                kind: CastKind::Downcast,
                narrowing_fit: Default::default(),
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
        let ctx = Context::new();
        let result = compile_hir_to_module(&hir, &ctx, "t");
        let errs = result.expect_err("downcast should bail out of codegen");
        // The structured `Unsupported` variant and its `feature` payload, not a
        // `Debug` round-trip.
        assert!(
            errs.iter().any(|e| matches!(
                e,
                CodegenError::Unsupported { feature } if feature.contains("downcast")
            )),
            "errors should be an Unsupported variant mentioning downcast: {:?}",
            errs
        );
    }

    /// Build `fn f(n : <from>) : <to> { return <cast>(n); }` with an
    /// opaque parameter operand (not a literal) so the cast instruction
    /// survives IR-build-time constant folding, and return the emitted
    /// IR text.
    fn compile_cast_of_param(from: HirType, to: HirType, kind: CastKind) -> String {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            from.clone(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(src),
                to: to.clone(),
                kind,
                narrowing_fit: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: from,
                ..Default::default()
            }],
            return_type: to,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("cast must compile");
        module.verify().expect("emitted IR must verify");
        module.ir_text()
    }

    /// `i32 → i64` widening with the default (signed) stamp must emit `sext`; a
    /// `zext` would widen `-1_i32` to `4294967295_i64`.
    #[test]
    fn i32_to_i64_emits_sext() {
        let ir = compile_cast_of_param(HirType::I32, HirType::I64, CastKind::IntWidening);
        assert!(
            ir.contains("sext i32 %load.param.0 to i64"),
            "signed IntWidening i32→i64 must emit sext — IR:\n{ir}"
        );
        assert!(
            !ir.contains("zext i32"),
            "signed IntWidening must NOT emit zext — IR:\n{ir}"
        );
    }

    /// `IntWidening` stamped [`axle_hir_core::ty::ScalarSignedness::Unsigned`] must emit
    /// `zext`, not `sext`: the codegen half of the split `int_widen` implements,
    /// honouring the stamp rather than assuming `Signed`.
    #[test]
    fn unsigned_int_widening_emits_zext_not_sext() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::Unsigned,
                expr: Box::new(src),
                to: HirType::I64,
                kind: CastKind::IntWidening,
                narrowing_fit: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: HirType::I32,
                ..Default::default()
            }],
            return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("cast must compile");
        module.verify().expect("emitted IR must verify");
        let ir = module.ir_text();
        assert!(
            ir.contains("zext i32 %load.param.0 to i64"),
            "Unsigned-stamped IntWidening must emit zext — IR:\n{ir}"
        );
        assert!(
            !ir.contains("sext i32"),
            "Unsigned-stamped IntWidening must NOT emit sext — IR:\n{ir}"
        );
    }

    /// `IntToFloat` emits the opcode its stamp names, both ways.
    ///
    /// The pair is the assertion: `sitofp` and `uitofp` agree on every input whose
    /// top bit is clear, so a branch that picked the label and left the opcode
    /// behind yields valid IR and a wrong number only above `i64::MAX / 2`.
    /// `tests/samples/compile_pass/types/unsigned_decl_and_print.axle` is the
    /// end-to-end half; this one names the instruction.
    #[test]
    fn int_to_float_emits_the_opcode_its_stamp_names() {
        fn ir_for(signedness: ScalarSignedness) -> String {
            let src = HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                HirExprKind::Param(ParamId::new(0)),
            );
            let cast = HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::F64,
                HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                    signedness,
                    expr: Box::new(src),
                    to: HirType::F64,
                    kind: CastKind::IntToFloat,
                    narrowing_fit: Default::default(),
                }),
            );
            let f = HirFunction {
                name: "f".into(),
                params: vec![HirParameter {
                    id: ParamId::new(0),
                    name: "n".into(),
                    ty: HirType::I64,
                    ..Default::default()
                }],
                return_type: HirType::F64,
                body: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                    Span::dummy(),
                ),
                ..Default::default()
            };
            let mut hir = HirProgram::new();
            hir.push_function(f);
            let ctx = Context::new();
            let module = compile_hir_to_module(&hir, &ctx, "t").expect("cast must compile");
            module.verify().expect("emitted IR must verify");
            module.ir_text()
        }

        let signed = ir_for(ScalarSignedness::Signed);
        assert!(
            signed.contains("sitofp") && !signed.contains("uitofp"),
            "a Signed stamp must emit sitofp alone — IR:
{signed}"
        );
        let unsigned = ir_for(ScalarSignedness::Unsigned);
        assert!(
            unsigned.contains("uitofp") && !unsigned.contains("sitofp"),
            "an Unsigned stamp must emit uitofp alone — IR:
{unsigned}"
        );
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
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(src),
                to: nullable_i32.clone(),
                kind: CastKind::NullableWrap,
                narrowing_fit: Default::default(),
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
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "t")
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn f64_to_f32_emits_fptrunc() {
        let ir = compile_cast_of_param(HirType::F64, HirType::F32, CastKind::FloatTruncation);
        assert!(
            ir.contains("fptrunc double %load.param.0 to float"),
            "FloatTruncation f64→f32 must emit fptrunc — IR:\n{ir}"
        );
    }

    /// `f32 → f64` widening must emit `fpext`, the mirror of
    /// [`f64_to_f32_emits_fptrunc`] — a swapped `fptrunc`/`fpext` pair
    /// would silently lose precision going the wrong direction.
    #[test]
    fn f32_to_f64_emits_fpext() {
        let ir = compile_cast_of_param(HirType::F32, HirType::F64, CastKind::FloatWidening);
        assert!(
            ir.contains("fpext float %load.param.0 to double"),
            "FloatWidening f32→f64 must emit fpext — IR:\n{ir}"
        );
    }

    /// `IntTruncation` routes through `width_match` → `match_int_width`, which on
    /// a wider→narrower pair emits `trunc`.
    #[test]
    fn i64_to_i32_emits_trunc() {
        let ir = compile_cast_of_param(HirType::I64, HirType::I32, CastKind::IntTruncation);
        assert!(
            ir.contains("trunc i64 %load.param.0 to i32"),
            "IntTruncation i64→i32 must emit trunc — IR:\n{ir}"
        );
    }

    /// `Reinterpret` on same-width int types (here `i64 ↔ i64` via a
    /// pointer round-trip is out of scope; same-width `i32` reinterpret
    /// is a same-type no-op path exercised through `ptr`/`i64` below) —
    /// this test locks the `ptr → i64` half: `Reinterpret` from a pointer
    /// to an integer must emit `ptrtoint`, the sanctioned lowering for
    /// `unsafe` pointer arithmetic (`p as i64`).
    #[test]
    fn reinterpret_ptr_to_int_emits_ptrtoint() {
        let ir = compile_cast_of_param(
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirType::I64,
            CastKind::Reinterpret,
        );
        assert!(
            ir.contains("ptrtoint ptr %load.param.0 to i64"),
            "Reinterpret ptr→i64 must emit ptrtoint — IR:\n{ir}"
        );
    }

    /// `Reinterpret` from an integer to a pointer must emit `inttoptr` —
    /// the other half of the `unsafe` pointer-arithmetic round-trip
    /// (`(p as i64 + n) as ptr<T>`). A `ptrtoint`/`inttoptr` mix-up here
    /// would silently reinterpret the wrong operand kind.
    #[test]
    fn reinterpret_int_to_ptr_emits_inttoptr() {
        let ir = compile_cast_of_param(
            HirType::I64,
            HirType::Ptr(Some(Box::new(HirType::I32))),
            CastKind::Reinterpret,
        );
        assert!(
            ir.contains("inttoptr i64 %load.param.0 to ptr"),
            "Reinterpret i64→ptr must emit inttoptr — IR:\n{ir}"
        );
    }

    /// `Reinterpret` between two pointer types is a typeless no-op under
    /// opaque pointers — the operand must flow straight to `ret ptr`
    /// with NO `bitcast` / `ptrtoint` / `inttoptr` in between.
    #[test]
    fn reinterpret_ptr_to_ptr_is_a_no_op() {
        let ir = compile_cast_of_param(
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirType::Ptr(Some(Box::new(HirType::I64))),
            CastKind::Reinterpret,
        );
        assert!(
            !ir.contains("bitcast") && !ir.contains("ptrtoint") && !ir.contains("inttoptr"),
            "Reinterpret ptr→ptr must be a pure pass-through — IR:\n{ir}"
        );
        assert!(
            ir.contains("ret ptr %load.param.0"),
            "Reinterpret ptr→ptr must return the operand unchanged — IR:\n{ir}"
        );
    }

    /// `Reinterpret` on a cross-category pair (here `ptr → f64`, which
    /// hits none of `reinterpret`'s matched arms) must surface a typed
    /// internal error, not a mis-cast or an abort inside a narrowing. Sema's
    /// classifier is only supposed to stamp `Reinterpret` on a
    /// same-category pair; this exercises the defensive catch-all.
    #[test]
    fn reinterpret_cross_category_is_internal_error() {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirExprKind::Param(ParamId::new(0)),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(src),
                to: HirType::F64,
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: HirType::Ptr(Some(Box::new(HirType::I32))),
                ..Default::default()
            }],
            return_type: HirType::F64,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("ptr→f64 Reinterpret must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "cross-category Reinterpret must be a typed Internal error — got {errs:?}"
        );
    }

    /// `EnumToInt` on a nullary variant unwraps the loaded `{ tag }`
    /// wrapper struct (`EnumCtor` here materialises exactly that shape)
    /// via `extractvalue`, then reconciles the tag width with the target
    /// int (same width here ⇒ identity). Locks the `extractvalue`
    /// unwrap step distinctly from the `ScopedPath` bare-tag path
    /// (which never produces a struct to extract from).
    #[test]
    fn enum_to_int_unwraps_wrapper_struct_via_extractvalue() {
        let mut hir = HirProgram::new();
        let e_id = hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            traits: Vec::new(),
            methods: Vec::new(),
            variants: vec![axle_hir::program::HirEnumVariant {
                name: "A".into(),
                fields: vec![],
                discriminant: 5,
                span: Span::dummy(),
            }],
            span: Span::dummy(),
        });
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: VariantIndex::new(0),
                discriminant: 5,
                payload: vec![],
            },
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(ctor),
                to: HirType::I32,
                kind: CastKind::EnumToInt,
                narrowing_fit: Default::default(),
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
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("EnumToInt must compile");
        module.verify().expect("emitted IR must verify");
        let ir = module.ir_text();
        assert!(
            ir.contains("extractvalue %T.E %enum.val, 0"),
            "EnumToInt must unwrap the wrapper struct via extractvalue — IR:\n{ir}"
        );
        assert!(
            ir.contains("store i32 5, ptr %enum.tag.ptr") && ir.contains("ret i32 %enum.tag"),
            "EnumToInt on E::A must store discriminant 5 and return the unwrapped tag — IR:\n{ir}"
        );
    }

    /// [`compile_cast_of_param`] with the operand signedness and the narrowing fit
    /// chosen by the caller, since those stamps pick the instruction and its flags.
    fn compile_cast_with(
        from: HirType,
        to: HirType,
        kind: CastKind,
        signedness: ScalarSignedness,
        narrowing_fit: Stamped<NarrowingFit>,
    ) -> String {
        let src = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            from.clone(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness,
                expr: Box::new(src),
                to: to.clone(),
                kind,
                narrowing_fit,
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: from,
                ..Default::default()
            }],
            return_type: to,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(cast)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("cast must compile");
        module.verify().expect("emitted IR must verify");
        module.ir_text()
    }

    /// A float to a signed integer saturates through the signed intrinsic. The
    /// unsigned one would clamp a negative input to zero rather than to the target's
    /// minimum.
    #[test]
    fn test_float_to_int_signed_target_uses_fptosi_sat() {
        let ir = compile_cast_of_param(HirType::F64, HirType::I32, CastKind::FloatToInt);
        assert!(ir.contains("@llvm.fptosi.sat.i32.f64"), "IR was:\n{ir}");
        assert!(!ir.contains("fptoui"), "IR was:\n{ir}");
    }

    /// A single-precision source converts at its own width: widening it first
    /// would add a `fpext` the conversion does not need.
    #[test]
    fn test_float_to_int_f32_source_converts_without_widening() {
        let ir = compile_cast_of_param(HirType::F32, HirType::I64, CastKind::FloatToInt);
        assert!(ir.contains("@llvm.fptosi.sat.i64.f32"), "IR was:\n{ir}");
        assert!(!ir.contains("fpext"), "IR was:\n{ir}");
    }

    /// A float to an unsigned integer saturates through the unsigned intrinsic.
    #[test]
    fn test_float_to_int_unsigned_target_uses_fptoui_sat() {
        let ir = compile_cast_with(
            HirType::F64,
            HirType::U32,
            CastKind::FloatToInt,
            ScalarSignedness::Unsigned,
            Stamped::conservative(NarrowingFit::Unknown),
        );
        assert!(ir.contains("@llvm.fptoui.sat.i32.f64"), "IR was:\n{ir}");
        assert!(!ir.contains("llvm.fptosi"), "IR was:\n{ir}");
    }

    /// A truncation whose operand sema proved fits the target carries `nsw`, which is
    /// the one claim the signed reading of the narrowing makes.
    #[test]
    fn test_narrowing_with_a_signed_fit_carries_nsw() {
        let ir = compile_cast_with(
            HirType::I64,
            HirType::I32,
            CastKind::IntTruncation,
            ScalarSignedness::Signed,
            Stamped::conservative(NarrowingFit::SignedValue),
        );
        assert!(
            ir.contains("trunc nsw i64 %load.param.0 to i32"),
            "IR was:\n{ir}"
        );
    }

    /// Without a proven fit a truncation is the plain wrap, with no flag claimed.
    #[test]
    fn test_narrowing_without_a_fit_carries_no_flag() {
        let ir = compile_cast_with(
            HirType::I64,
            HirType::I32,
            CastKind::IntTruncation,
            ScalarSignedness::Signed,
            Stamped::conservative(NarrowingFit::Unknown),
        );
        assert!(
            ir.contains("trunc i64 %load.param.0 to i32"),
            "IR was:\n{ir}"
        );
        assert!(!ir.contains("nsw"), "IR was:\n{ir}");
    }

    /// An unsigned byte widened to a 32-bit integer zero-extends: its high bit is data,
    /// not a sign.
    #[test]
    fn test_int_widening_of_unsigned_byte_zero_extends() {
        let ir = compile_cast_with(
            HirType::U8,
            HirType::I32,
            CastKind::IntWidening,
            ScalarSignedness::Unsigned,
            Stamped::conservative(NarrowingFit::Unknown),
        );
        assert!(ir.contains("zext i8 %load.param.0 to i32"), "IR was:\n{ir}");
        assert!(!ir.contains("sext"), "IR was:\n{ir}");
    }

    /// An enum with an unsigned byte backing and a discriminant whose high bit is set
    /// widens to `i32` by zero-extension; a sign extension would turn 200 into a
    /// negative number.
    #[test]
    fn test_enum_to_int_unsigned_backing_zero_extends_the_tag() {
        const HIGH_BIT_DISCRIMINANT: i128 = 200;
        let mut hir = HirProgram::new();
        let e_id = hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::U8,
            traits: Vec::new(),
            methods: Vec::new(),
            variants: vec![axle_hir::program::HirEnumVariant {
                name: "A".into(),
                fields: vec![],
                discriminant: HIGH_BIT_DISCRIMINANT,
                span: Span::dummy(),
            }],
            span: Span::dummy(),
        });
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: VariantIndex::new(0),
                discriminant: HIGH_BIT_DISCRIMINANT,
                payload: vec![],
            },
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: ScalarSignedness::Unsigned,
                expr: Box::new(ctor),
                to: HirType::I32,
                kind: CastKind::EnumToInt,
                narrowing_fit: Default::default(),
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
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("EnumToInt must compile");
        module.verify().expect("emitted IR must verify");
        let ir = module.ir_text();
        assert!(ir.contains("zext i8 "), "IR was:\n{ir}");
        assert!(!ir.contains("sext i8"), "IR was:\n{ir}");
    }
}
