//! HIR `Cast` expression lowering.
//!
//! The `CastKind` carried by the HIR tells us exactly which LLVM
//! instruction to emit — sema already classified the (source,
//! target) pair.

use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_hir::{CastKind, NarrowingFit, ScalarSignedness};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::{Int, Value};
use axle_codegen_kernel::types::{IntRepr, Repr};
use axle_codegen_kernel::widths::IntWrapFlags;
use axle_codegen_kernel::{downcast, module};

use super::narrow_guard::checked_narrow;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::{aggregates, nullable};
use crate::labels;

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    c: &axle_hir::HirCastExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let (expr, to, kind, signedness) = (&c.expr, &c.to, c.kind, c.signedness);
    let v = cg.lower_expr(expr)?;
    let target_ty = cg.mcg.type_mapper.map(to)?;
    match kind {
        // The source signedness (sema stamp) picks `zext` vs `sext` on the
        // widening — an unsigned source zero-extends, and reading the stamp
        // is what keeps a `u8` from arriving negative. Truncation is
        // signedness-invariant.
        CastKind::IntWidening => int_widen(cg, v, target_ty, signedness),
        CastKind::IntTruncation => narrow(cg, v, target_ty, c.narrowing_fit.value, signedness),
        // The same conversion, with the claim it carries checked.
        CastKind::CheckedIntNarrowing => {
            checked_narrow(cg, v, &c.expr.ty, to, target_ty, signedness)
        }
        CastKind::IntToFloat => int_to_float(cg, v, target_ty, signedness),
        CastKind::FloatToInt => float_to_int(cg, v, target_ty, signedness),
        CastKind::FloatWidening => fpext(cg, v, target_ty),
        CastKind::FloatTruncation => fptrunc(cg, v, target_ty),
        CastKind::Reinterpret => reinterpret(cg, v, target_ty),
        // `ptr → extern "C" (…) => R`. Both sides are one opaque pointer in
        // LLVM, so the value passes through unchanged — there is nothing to
        // convert, which is exactly why the cast exists on the Axle side and
        // not here: it is where the type changes and where the `unsafe` gate
        // sits, not where an instruction is emitted.
        CastKind::PtrToFn => Ok(v),
        // `enum → int` — unwrap the single-field `{ tag }` wrapper to its
        // discriminant, then reconcile the tag width with the target int.
        CastKind::EnumToInt => {
            let tag = aggregates::unwrap_enum_tag(cg, v)?;
            cg.match_int_width(
                downcast::expect_int(tag, "unwrapped enum tag is an integer discriminant")?,
                downcast::expect_int_type(target_ty, "EnumToInt cast target is an integer type")?,
                // The stamp, which for an enum operand is its **backing**
                // type's rule (`hir_analyses::scalar_signedness`): a tag of
                // `enum E : u8` widens with `zext` and one of `enum E : i8`
                // with `sext`. Reading `User(id)`'s own default here would
                // sign-extend `E::B = 200` into `-56`.
                signedness,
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
        CastKind::NullableWrap => nullable::coerce_nullable_boundary(cg, to, v),
        // `T | null → T` after a proven-non-null narrowing — extract the
        // payload from the tagged struct; a pointer-shaped nullable is
        // already its payload, so it passes through.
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
/// advanced past it — the pointer every array reader expects, the length one
/// word before it.
fn shared_array_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    handle: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let handle = downcast::expect_ptr(handle, "a `Shared<T[]>` handle is a pointer")?;
    let payload =
        cg.ir()
            .payload_past_header(handle, ARRAY_HEADER_SIZE, labels::LL_SHARED_ARRAY_PAYLOAD)?;
    Ok(payload.into())
}

/// Widen an integer whose source signedness is the sema stamp — a thin
/// name over [`ProgramCodegen::match_int_width`], which is where the
/// `zext` / `sext` choice is made. The fact is read off the stamp, never
/// re-derived from the value's width.
fn int_widen<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    width_match(cg, v, target_ty, signedness)
}

/// Narrow an integer to `target_ty`, carrying `nsw` when sema proved the operand
/// fits it.
///
/// The flag is worth nothing at this instruction and everything at the round
/// trip: a narrow API (`get(i : i32)` reached with an `i64` index) becomes
/// `sext (trunc x)` once inlining brings the two halves together, and LLVM folds
/// that back to `x` only when the truncation says the high bits were unused.
/// Unstamped, the pair survives every optimisation level.
///
/// A width that needs no truncation at all (equal, or a widening reached through
/// this arm) routes to [`width_match`] unchanged — there is no truncation to
/// flag, and claiming otherwise on a `sext` would be a flag on the wrong opcode.
fn narrow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
    fit: axle_hir::NarrowingFit,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    if fit != NarrowingFit::SignedValue {
        return width_match(cg, v, target_ty, signedness);
    }
    let iv = downcast::expect_int(v, "IntTruncation cast source lowers to an integer")?;
    let target =
        downcast::expect_int_type(target_ty, "IntTruncation cast target is an integer type")?;
    if iv.bits() <= target.bits() {
        return width_match(cg, v, target_ty, signedness);
    }
    Ok(cg
        .ir()
        .int_truncate_flags(iv, target, IntWrapFlags::NSW, labels::LL_TRUNC)?
        .into())
}

/// Reconcile an int value's width against `target_ty` via the single
/// [`ProgramCodegen::match_int_width`] helper. `IntWidening` and
/// `IntTruncation` both route here: the helper picks the extension from
/// `signedness` and the direction from the runtime width pair, so a sema
/// mis-classification (e.g. an `IntTruncation` stamped on an equal-width
/// pair) degrades to a defensive identity rather than a raw
/// `build_int_truncate` LLVM-verifier crash.
fn width_match<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    cg.match_int_width(
        downcast::expect_int(
            v,
            "width_match reconciles an integer value against the target int width",
        )?,
        downcast::expect_int_type(target_ty, "int-width cast target is an integer type")?,
        signedness,
    )
    .map(Into::into)
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Reconcile `iv`'s width with `target`: identity when equal, `trunc`
    /// when wider, and on a widening the extension `signedness` names —
    /// `sext` for a signed source, `zext` for an unsigned one. This is the
    /// single int-width reconciliation point in codegen: the `IntWidening`
    /// / `IntTruncation` cast lowering, the arithmetic-operand coercion and
    /// the `EnumToInt` tag reconciliation all route through it, so the rule
    /// has one home and two paths cannot pick different opcodes for the
    /// same widening.
    ///
    /// The witness is a **parameter, not a derivation**: the high bits a
    /// widening invents are a fact about the source *type*, and an LLVM
    /// value's width cannot tell a `u32` from an `i32` (CONV-001). `i1` is
    /// the one case decided here rather than passed in — `bool` classifies
    /// as signed, and a `sext` would land `true` as `-1`.
    pub(in crate::hir_codegen) fn match_int_width(
        &self,
        iv: Int<'ctx>,
        target: IntRepr<'ctx>,
        signedness: ScalarSignedness,
    ) -> Result<Int<'ctx>, CodegenError> {
        let got = iv.bits();
        let want = target.bits();
        if got == want {
            return Ok(iv);
        }
        if got < want {
            if got == 1 || !signedness.is_signed() {
                Ok(self.ir().int_z_extend(iv, target, labels::LL_ZEXT)?)
            } else {
                Ok(self.ir().int_s_extend(iv, target, labels::LL_SEXT)?)
            }
        } else {
            Ok(self.ir().int_truncate(iv, target, labels::LL_TRUNC)?)
        }
    }
}

/// Int → float, `sitofp` or `uitofp` as the stamp says. The two differ on
/// exactly the top half of the source's range: `u64(2^63)` is `9.22e18` read
/// unsigned and `-9.22e18` read signed.
fn int_to_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let iv = downcast::expect_int(v, "IntToFloat cast source lowers to an integer")?;
    let float_ty =
        downcast::expect_float_type(target_ty, "IntToFloat cast target is a float type")?;
    // One door, one fact: the signedness and the label it prints under travel
    // together, so a branch cannot pick one and forget the other.
    let (of, name) = match signedness {
        ScalarSignedness::Signed => (Signedness::Signed, labels::LL_SITOFP),
        ScalarSignedness::Unsigned => (Signedness::Unsigned, labels::LL_UITOFP),
    };
    Ok(cg.ir().int_to_float(iv, float_ty, of, name)?.into())
}

/// Float → signed int via the **saturating** intrinsic
/// `@llvm.fptosi.sat.iN.fM`: out-of-range inputs clamp to the target
/// int bounds and NaN maps to `0`, so the conversion is total (never
/// poison). This is the single sanctioned float→int path — surface
/// `as` is rejected in sema (`coerce::type_ops::cast`), so every call
/// reaching here originates from a stdlib conversion (`Math::round`,
/// `Math::truncToInt` / `floorToInt` / `ceilToInt`).
fn float_to_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let fv = downcast::expect_float(v, "FloatToInt cast source lowers to a float")?;
    let int_ty = downcast::expect_int_type(target_ty, "FloatToInt cast target is an integer type")?;
    let float_bits = fv.repr().bits().bits();
    // The saturating intrinsic the *target* signedness names: `fptoui.sat`
    // clamps a negative input to `0`, where `fptosi.sat` would clamp it to
    // `INT_MIN` and hand an unsigned slot the largest value there is.
    let name = if signedness.is_signed() {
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
            downcast::expect_float(v, "FloatWidening cast source lowers to a float")?,
            downcast::expect_float_type(target_ty, "FloatWidening cast target is a float type")?,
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
            downcast::expect_float(v, "FloatTruncation cast source lowers to a float")?,
            downcast::expect_float_type(target_ty, "FloatTruncation cast target is a float type")?,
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
    v: Value<'ctx>,
    target_ty: Repr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    if let (Some(iv), Some(it)) = (v.as_int(), target_ty.as_int()) {
        // LLVM `bitcast` requires equal bit widths — sema's CastKind
        // classifier guarantees that for `Reinterpret`, but a regression there
        // would surface here as a cryptic LLVM verifier failure. Catch it
        // loudly.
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
        // `ptr -> i64` — LLVM `ptrtoint`. Used by user-side `unsafe` code
        // doing explicit pointer arith (`(p as i64 + i*4) as ptr<T>`).
        if let Some(it) = target_ty.as_int() {
            return Ok(cg.ir().ptr_to_int(p, it, labels::LL_PTR_TO_INT)?.into());
        }
    }
    // `i64 -> ptr` — LLVM `inttoptr`. Other half of the same pointer-arith
    // roundtrip.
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
    use axle_hir::{
        CastKind, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram,
        HirStmt, HirStmtKind, HirType, HirTypeDef, ParamId, ScalarSignedness,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::error::CodegenError;
    use crate::hir_codegen::expr::compile_hir_to_module;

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
        // Assert against the structured `Unsupported` variant +
        // its `feature` payload rather than a `format!("{:?}", e)`
        // round-trip. Decouples the test from the Debug representation
        // — adding fields to the enum cannot silently regress the
        // assertion.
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
            HirExprKind::Cast(axle_hir::HirCastExpr {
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

    /// `i32 → i64` widening must emit `sext` — every scalar Axle integer
    /// is signed today, so `IntWidening` with the default (signed) stamp
    /// routes through the sign-extending arm. A `zext` here would corrupt
    /// every negative `i32` widened to `i64` (e.g. `-1_i32` would widen to
    /// `4294967295_i64` instead of `-1_i64`).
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

    /// `IntWidening` stamped [`axle_hir::ScalarSignedness::Unsigned`]
    /// must emit `zext`, not `sext` — the codegen-side half of the
    /// signed/unsigned split `int_widen` implements. Unreachable from
    /// today's Axle source (every scalar int is signed), but the HIR
    /// contract allows it and codegen must honour the stamp it is given
    /// rather than always assuming `Signed` (CONV-001: the fact is
    /// sema's to stamp, codegen's only to read).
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
            HirExprKind::Cast(axle_hir::HirCastExpr {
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
    /// The pair is the assertion, and the reason the door takes the fact rather
    /// than being two doors: `sitofp` and `uitofp` agree on every input whose
    /// top bit is clear, so a branch that picked the label and left the opcode
    /// behind produces valid IR and a wrong number only above `i64::MAX / 2`.
    /// `tests/samples/compile_pass/types/unsigned_decl_and_print.axle` is the
    /// end-to-end half; this is the one that names the instruction.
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
                HirExprKind::Cast(axle_hir::HirCastExpr {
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
            HirExprKind::Cast(axle_hir::HirCastExpr {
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

    /// `IntTruncation` routes through `width_match` → `match_int_width`,
    /// which on a wider→narrower pair emits `trunc`. Exercises the
    /// defensive shared path (the previous `build_int_truncate`-raw
    /// lowering had no identity / mis-classification guard).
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
            HirExprKind::Cast(axle_hir::HirCastExpr {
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
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![axle_hir::HirEnumVariant {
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
                variant_index: 0,
                discriminant: 5,
                payload: vec![],
            },
        );
        let cast = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(axle_hir::HirCastExpr {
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
}
