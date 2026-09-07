//! HIR `Cast` expression lowering.
//!
//! The `CastKind` carried by the HIR tells us exactly which LLVM
//! instruction to emit — sema already classified the (source,
//! target) pair.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::labels;
use axle_codegen_kernel::{
    expect_float, expect_float_type, expect_int, expect_int_type, get_or_declare_fn, GuardAbort,
    IntWindow, WindowGuardLabels,
};
use axle_common::abi::narrow_trap;
use axle_hir::{CastKind, ScalarSignedness};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    c: &axle_hir::HirCastExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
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
            let tag = crate::hir_codegen::aggregates::unwrap_enum_tag(cg, v)?;
            cg.match_int_width(
                expect_int(tag, "unwrapped enum tag is an integer discriminant")?,
                expect_int_type(target_ty, "EnumToInt cast target is an integer type")?,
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

/// Widen an integer whose source signedness is the sema stamp — a thin
/// name over [`ProgramCodegen::match_int_width`], which is where the
/// `zext` / `sext` choice is made. The fact is read off the stamp, never
/// re-derived from the value's width.
fn int_widen<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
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
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    fit: axle_hir::NarrowingFit,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if fit != axle_hir::NarrowingFit::SignedValue {
        return width_match(cg, v, target_ty, signedness);
    }
    let iv = expect_int(v, "IntTruncation cast source lowers to an integer")?;
    let target = expect_int_type(target_ty, "IntTruncation cast target is an integer type")?;
    if iv.get_type().get_bit_width() <= target.get_bit_width() {
        return width_match(cg, v, target_ty, signedness);
    }
    Ok(cg
        .ir()
        .int_truncate_flags(
            iv,
            target,
            axle_codegen_kernel::IntWrapFlags::NSW,
            labels::LL_TRUNC,
        )?
        .into())
}

/// Emit `narrowChecked<T>(x)`: trap unless `x` is a value `T` holds, then convert.
///
/// The guard is up to two compares, one per bound the source can miss, and
/// which of them is needed is a question about the two **types** — a `u32`
/// source cannot be below a `u8`'s zero, an `i64` source can miss both ends
/// of an `i8`. Asking it here is reading type data to choose an instruction,
/// the same thing `match_int_width` does one function down; what codegen does
/// not decide is *whether* a check is wanted at all, which is the sema stamp
/// this arm is reached by.
///
/// Each bound gets its own guard rather than one `or` of two compares: the
/// abort block is cold and unreachable-terminated, so two of them cost two
/// branches on a path no correct execution takes, and each names which bound
/// was missed in the IR a reader lands on.
///
/// The compares are in the **source's** width, against the target's bounds
/// widened into it, and use the source's signedness predicates — a negative
/// `i32` must read as below `u8`'s zero, which an unsigned compare would
/// read as a very large value instead. That is the case the whole intrinsic
/// exists for.
fn checked_narrow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
    from: &axle_hir::HirType,
    to: &axle_hir::HirType,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let iv = expect_int(v, "CheckedIntNarrowing operand lowers to an integer")?;
    let target = expect_int_type(target_ty, "CheckedIntNarrowing target is an integer type")?;
    let (Some(src), Some(dst)) = (from.int_kind(), to.int_kind()) else {
        return Err(internal_err(msg::CHECKED_NARROWING_NON_INTEGER));
    };
    let (source, window) = (
        IntWindow::new(src.min(), src.max()),
        IntWindow::new(dst.min(), dst.max()),
    );
    // Sema emits this kind only where a check can fail, so a window that holds
    // every value of the source is its rule and the kernel's having drifted
    // apart. Asked here, before anything is emitted, rather than counted out
    // of the guard afterwards: the question is about the two types, the kernel
    // already answers it, and a second reading assembled from side effects is
    // one more thing that can disagree with the first.
    if window.holds_all_of(source) {
        return Err(internal_err(msg::CHECKED_NARROWING_CHECKS_NOTHING));
    }
    let trap = narrow_trap_args(cg, iv, signedness, dst)?;
    let guard = cg.ir().guard_int_window(
        iv,
        source,
        window,
        signedness.is_signed(),
        WindowGuardLabels {
            low_compare: labels::LL_NARROW_LO_CMP,
            high_compare: labels::LL_NARROW_HI_CMP,
            abort_block: labels::LL_NARROW_PANIC,
            ok_block: labels::LL_NARROW_OK,
            abort_call: labels::LL_NARROW_CALL,
        },
        GuardAbort {
            panic_fn: trap.panic_fn,
            args: &trap.words,
        },
    )?;
    // The abort path is cold — a judgement about this program, which is why
    // the kernel hands the branches back rather than deciding it.
    for br in guard.branches {
        branch_weights::attach(cg.context, br, BranchProfile::RuntimeErrorGuard)?;
    }
    cg.match_int_width(iv, target, signedness).map(Into::into)
}

/// Declare `axle_panic_narrow` and build the four words it is called with:
/// the refused value, the window it missed, and how to read them.
///
/// The reading word is the trap's ABI, not the guard's geometry — the runtime
/// takes it apart with the same [`narrow_trap`] constants — so it is built
/// here, beside the declaration, and the kernel's guard carries it as opaque
/// call arguments.
fn narrow_trap_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    iv: inkwell::values::IntValue<'ctx>,
    signedness: ScalarSignedness,
    dst: axle_common::IntKind,
) -> Result<NarrowTrap<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    // The trap names the value it refused, so the operand is widened to the
    // trap's `i64` once and shared by both guards. Emitted here, before the
    // guard, because both abort blocks must be dominated by it — not to save
    // an instruction. Both are cold, so the widening is the one part of the
    // trap that sits on the path an execution actually takes.
    let value = cg.match_int_width(iv, i64_ty, signedness)?;
    let readings = narrow_trap::Readings::new(!signedness.is_signed(), !dst.is_signed());
    let words = [
        value.into(),
        cg.ir().const_exact(i64_ty, dst.min())?.into(),
        cg.ir().const_exact(i64_ty, dst.max())?.into(),
        cg.ir()
            .const_exact(i64_ty, i128::from(readings.word()))?
            .into(),
    ];
    let panic_ty = cg.context.void_type().fn_type(&[i64_ty.into(); 4], false);
    let panic_fn = cg.declare_runtime_fn(axle_common::abi::symbol::PANIC_NARROW, panic_ty)?;
    Ok(NarrowTrap { panic_fn, words })
}

/// The abort a checked narrowing calls: the trap, and the four words it takes.
///
/// Named rather than a pair, because the two travel together to one call and
/// nothing at the site would catch them arriving in the wrong order
/// (CONV-014).
struct NarrowTrap<'ctx> {
    /// `axle_panic_narrow`, declared in this module.
    panic_fn: inkwell::values::FunctionValue<'ctx>,
    /// The refused value, the window it missed, and how to read them.
    words: [BasicMetadataValueEnum<'ctx>; 4],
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
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    cg.match_int_width(
        expect_int(
            v,
            "width_match reconciles an integer value against the target int width",
        )?,
        expect_int_type(target_ty, "int-width cast target is an integer type")?,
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
        iv: inkwell::values::IntValue<'ctx>,
        target: inkwell::types::IntType<'ctx>,
        signedness: ScalarSignedness,
    ) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
        let got = iv.get_type().get_bit_width();
        let want = target.get_bit_width();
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
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let iv = expect_int(v, "IntToFloat cast source lowers to an integer")?;
    let fty = expect_float_type(target_ty, "IntToFloat cast target is a float type")?;
    let out = if signedness.is_signed() {
        cg.ir().signed_int_to_float(iv, fty, labels::LL_SITOFP)?
    } else {
        cg.ir().unsigned_int_to_float(iv, fty, labels::LL_UITOFP)?
    };
    Ok(out.into())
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
    v: BasicValueEnum<'ctx>,
    target_ty: inkwell::types::BasicTypeEnum<'ctx>,
    signedness: ScalarSignedness,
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
    // The saturating intrinsic the *target* signedness names: `fptoui.sat`
    // clamps a negative input to `0`, where `fptosi.sat` would clamp it to
    // `INT_MIN` and hand an unsigned slot the largest value there is.
    let name = if signedness.is_signed() {
        labels::ll_fptosi_sat_intrinsic(int_ty.get_bit_width(), float_bits)
    } else {
        labels::ll_fptoui_sat_intrinsic(int_ty.get_bit_width(), float_bits)
    };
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

    /// Build `fn f(n : <from>) : <to> { return <cast>(n); }` with an
    /// opaque parameter operand (not a literal) so the cast instruction
    /// survives IR-build-time constant folding, and return the emitted
    /// IR text.
    fn compile_cast_of_param(from: HirType, to: HirType, kind: CastKind) -> String {
        use axle_hir::{HirParameter, ParamId};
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
                signedness: axle_hir::ScalarSignedness::default(),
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
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("cast must compile");
        module.verify().expect("emitted IR must verify");
        module.print_to_string().to_string()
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
        use axle_hir::{HirParameter, ParamId};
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
                signedness: axle_hir::ScalarSignedness::Unsigned,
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
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("cast must compile");
        module.verify().expect("emitted IR must verify");
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("zext i32 %load.param.0 to i64"),
            "Unsigned-stamped IntWidening must emit zext — IR:\n{ir}"
        );
        assert!(
            !ir.contains("sext i32"),
            "Unsigned-stamped IntWidening must NOT emit sext — IR:\n{ir}"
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
                signedness: axle_hir::ScalarSignedness::default(),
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
        let ctx = Context::create();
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
    /// internal error, not a mis-cast or a panic inside inkwell. Sema's
    /// classifier is only supposed to stamp `Reinterpret` on a
    /// same-category pair; this exercises the defensive catch-all.
    #[test]
    fn reinterpret_cross_category_is_internal_error() {
        use axle_hir::{HirParameter, ParamId};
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
                signedness: axle_hir::ScalarSignedness::default(),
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
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("ptr→f64 Reinterpret must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, crate::error::CodegenError::Internal { .. })),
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
        let e_id = hir.add_type(axle_hir::HirTypeDef::Enum {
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
                signedness: axle_hir::ScalarSignedness::default(),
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
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("EnumToInt must compile");
        module.verify().expect("emitted IR must verify");
        let ir = module.print_to_string().to_string();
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
