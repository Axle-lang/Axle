//! `Movemask` — pack each lane's MSB into the low `lanes` bits of an
//! `i32`. The canonical post-comparison reducer for SwissTable
//! probing and similar bit-scan patterns.
//!
//! Portable lowering: `icmp slt v, 0` produces `<lanes x i1>`
//! (lane bit set ⇔ original MSB set); a bitcast packs the bool
//! vector into an `i<lanes>`; a final `zext` widens to `i32`. LLVM
//! folds the sequence to the host's native instruction
//! (x86 `pmovmskb` for `i8x16`, NEON `vqmovn` shapes, etc.) during
//! DAG legalisation, so we don't bind the platform intrinsic by hand.
//!
//! Float lanes are rejected here as a codegen invariant: sema only
//! routes integer-lane `Movemask` (the `simd_movemask_i8x16`
//! shorthand). A float surface would need a bitcast to the
//! integer-lane shape before the compare.

use std::num::NonZeroU32;

use inkwell::values::{BasicValueEnum, IntValue, VectorValue};

use axle_codegen_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_kernel::downcast;
use axle_hir::{HirExpr, VectorShape};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

pub(super) fn lower_movemask<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    if shape.elem.is_float() {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    let v = downcast::expect_vector(
        cg.lower_expr(&args[0])?,
        "movemask: operand is an integer-lane vector",
    )?;
    let zero = v.get_type().const_zero();
    let cmp = cg.ir().vector_int_compare(
        IntCmp::signed(OrderRel::Lt),
        v,
        zero,
        labels::LL_VEC_MOVEMASK,
    )?;
    pack_lane_bits(cg, shape, cmp)
}

/// `a.eq(b).movemask()` fused — [`axle_hir::VectorOp::EqMovemask`], built by
/// `hir_passes::peephole`.
///
/// The `icmp eq` already produces the `<lanes x i1>` the pack step wants, so
/// the pair's two round-trip instructions never exist: no `sext` up to the
/// lane width for a mask nobody reads as a mask, and no `icmp slt v, 0` to
/// undo it.
///
/// Integer lanes only. A float-lane pair is never fused — the pass builds
/// this op only over an `Eq` whose shape the [`lower_movemask`] arm would
/// have accepted — and is rejected here on the same invariant.
pub(super) fn lower_eq_movemask<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    if shape.elem.is_float() {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }
    let a = downcast::expect_vector(cg.lower_expr(&args[0])?, "eq.movemask: lhs is a vector")?;
    let b = downcast::expect_vector(cg.lower_expr(&args[1])?, "eq.movemask: rhs is a vector")?;
    let cmp = cg
        .ir()
        .vector_int_compare(IntCmp::Eq, a, b, labels::LL_VEC_EQ_MOVEMASK)?;
    pack_lane_bits(cg, shape, cmp)
}

/// Pack a `<lanes x i1>` predicate into the low `lanes` bits of an `i32` —
/// the half both movemask forms share once they hold the predicate.
///
/// LLVM folds `bitcast` + `zext` to the host's native instruction (x86
/// `pmovmskb` for `i8x16`, the NEON shapes, …) during DAG legalisation, so
/// the platform intrinsic is never bound by hand.
fn pack_lane_bits<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    shape: VectorShape,
    cmp: VectorValue<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // `<lanes x i1>` bitcasts directly to `i<lanes>` (low bit = lane 0).
    // `lanes` is non-zero by `VectorShape` construction; the
    // `NonZeroU32::new` cannot return `None` here, but we route any
    // future zero-lane shape through the same invariant diagnostic.
    let packed_ty = cg
        .context
        .custom_width_int_type(
            NonZeroU32::new(shape.lanes)
                .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?,
        )
        .map_err(|_| internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE))?;
    let packed: IntValue<'ctx> = downcast::expect_int(
        cg.ir()
            .bit_cast(cmp, packed_ty, labels::LL_VEC_MOVEMASK_PACKED)?,
        "movemask: bitcast packs lane bits into an integer",
    )?;
    let i32_ty = cg.context.i32_type();
    let widened = cg
        .ir()
        .int_z_extend(packed, i32_ty, labels::LL_VEC_MOVEMASK)?;
    Ok(widened.into())
}

#[cfg(test)]
mod tests {
    use crate::error::CodegenError;
    use axle_hir::ParamId;

    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, VectorElem, VectorOp, VectorShape,
    };
    use inkwell::context::Context;

    fn sp() -> Span {
        Span::dummy()
    }

    fn splat(shape: VectorShape, scalar: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Splat,
                },
                args: vec![scalar],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `i8x16.movemask(splat(p))` — pack each lane's MSB into the low
    /// 16 bits of an `i32`. The lowering is `icmp slt 0` → `bitcast
    /// <16 x i1> to i16` → `zext to i32`; the test verifies the IR
    /// (a float lane or a wrong bitcast width would fail
    /// `module.verify()`).
    ///
    /// The splat scalar is a runtime `i8` parameter, not a constant:
    /// LLVM 21 folds a constant-splat sign test all the way to the
    /// resulting `i32` constant, eliding the very `bitcast`/`zext` pack
    /// this test observes. A non-constant source keeps the sequence.
    #[test]
    fn test_lower_movemask_i8x16_packs_msbs_verifies() {
        let i8x16 = VectorShape::new(VectorElem::I8, 16);
        let scalar = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I8,
            HirExprKind::Param(ParamId::new(0)),
        );
        let movemask = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: i8x16,
                    op: VectorOp::Movemask,
                },
                args: vec![splat(i8x16, scalar)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![axle_hir::HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::I8,
                ..Default::default()
            }],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(movemask)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("movemask must compile");
        module.verify().expect("movemask IR must verify");
        let ir = module.print_to_string().to_string();
        // The sign test of the runtime splat keeps the `icmp slt`; the
        // load-bearing pack — `bitcast <N x i1>` to an integer then
        // `zext` to i32 — is what this checks.
        assert!(
            ir.contains("bitcast") && ir.contains("zext"),
            "movemask packs the sign-bit mask via bitcast + zext — IR:\n{ir}"
        );
    }

    /// A float-lane movemask is a codegen invariant breach (sema only
    /// routes integer lanes here) and must surface a typed error, never
    /// a panic.
    #[test]
    fn test_lower_movemask_float_lane_errors() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let scalar = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F32,
            HirExprKind::FloatLiteral(1.0),
        );
        let movemask = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: f32x4,
                    op: VectorOp::Movemask,
                },
                args: vec![splat(f32x4, scalar)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(movemask)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("a float-lane movemask must be rejected in codegen");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "float-lane movemask must surface a typed Internal error — got {errs:?}"
        );
    }
}
