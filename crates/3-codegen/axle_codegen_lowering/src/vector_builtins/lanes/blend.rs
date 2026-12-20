//! Lane-blending ops: `Select` (masked), `Shuffle` (permute) and its general
//! form `Permute` (two sources, any result lane count).
//!
//! These reuse pure LLVM ops (`select` / `shufflevector`) with no
//! runtime trampoline — neither benefits from CPU-specific kernels at
//! the granularity we dispatch.

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::vector_builtins::{vec_llvm_ty, ProgramCodegen};

/// `Tx<L>.select(mask, a, b)` — masked blend.
///
/// `mask` is an `iNxL` vector where lane `i` is non-zero iff the result should
/// take `a[i]`. We collapse it to `<L x i1>` via `icmp ne 0` then emit LLVM's
/// `select`.
///
/// Sema (E0716) is the line of defence on mask shape; we only sanity-check the
/// LLVM result type matches `<lanes x elem>` since LLVM accepts a wide range of
/// `select` shapes silently.
pub(in crate::vector_builtins) fn lower_select<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let mask_vec = downcast::expect_vector(
        cg.lower_expr(&args[0])?,
        msg::SELECT_MASK_LOWERS_TO_A_VECTOR,
    )?;
    let a_vec =
        downcast::expect_vector(cg.lower_expr(&args[1])?, msg::SELECT_A_OPERAND_IS_A_VECTOR)?;
    let b_vec =
        downcast::expect_vector(cg.lower_expr(&args[2])?, msg::SELECT_B_OPERAND_IS_A_VECTOR)?;
    let mask_ll_ty = mask_vec.repr();
    let zero = mask_ll_ty.const_zero();
    let cmp = cg
        .ir()
        .vector_int_compare(IntCmp::Ne, mask_vec, zero, labels::LL_VEC_SELECT)?;
    let blended = cg.ir().blend(cmp, a_vec, b_vec, labels::LL_VEC_SELECT)?;
    let want = vec_llvm_ty(cg, shape)?;

    if blended.repr() != want {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }

    Ok(blended.into())
}

/// `Tx<L>.shuffle(v, indices)` — permute lanes of `v` by a const
/// index vector.
///
/// LLVM's `shufflevector` requires the mask to be a CONSTANT
/// `<lanes x i32>` vector. Sema (E0716) validates the indices
/// argument shape; reaching codegen with a non-const mask means
/// that check was bypassed and LLVM IR verification will reject
/// the module at link time.
pub(in crate::vector_builtins) fn lower_shuffle<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let v_in = downcast::expect_vector(
        cg.lower_expr(&args[0])?,
        msg::SHUFFLE_SOURCE_OPERAND_IS_A_VECTOR,
    )?;
    let mask = cg
        .lower_expr(&args[1])?
        .as_vector()
        .ok_or_else(|| internal_err(msg::VECTOR_SHUFFLE_MASK_NOT_VECTOR))?;
    let want = vec_llvm_ty(cg, shape)?;
    let unread = want.poison();
    let out = cg
        .ir()
        .shuffle_vector(v_in, unread, mask, labels::LL_VEC_SHUFFLE)?;
    // Symmetric with `lower_select`: LLVM derives the shuffle result
    // width from the index mask, so a mask whose lane count drifts from
    // `shape` would silently yield the wrong vector width.
    if out.repr() != want {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }

    Ok(out.into())
}

/// `a.shuffle(b, indices)` / `a.shuffle(indices)` into another lane count —
/// [`axle_hir_core::vector::VectorOp::Permute`]. Args `[a, mask]` or `[a, b, mask]`; the
/// mask is the constant `<lanes x i32>` sema built from the indices, and its
/// length is the result's lane count.
///
/// A one-source permute passes `a`'s own `poison` as the second operand, which
/// sema's index bound never reaches.
pub(in crate::vector_builtins) fn lower_permute<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    lanes: u32,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let (first, second, mask) = match args {
        [a, mask] => (a, None, mask),
        [a, b, mask] => (a, Some(b), mask),
        _ => return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA)),
    };

    let a = downcast::expect_vector(cg.lower_expr(first)?, msg::SHUFFLE_SOURCE_IS_A_VECTOR)?;
    let b = match second {
        Some(b) => {
            downcast::expect_vector(cg.lower_expr(b)?, msg::SHUFFLE_SECOND_SOURCE_IS_A_VECTOR)?
        }
        None => a.repr().poison(),
    };

    let mask = cg
        .lower_expr(mask)?
        .as_vector()
        .ok_or_else(|| internal_err(msg::VECTOR_SHUFFLE_MASK_NOT_VECTOR))?;
    let out = cg.ir().shuffle_vector(a, b, mask, labels::LL_VEC_PERMUTE)?;
    if out.repr() != vec_llvm_ty(cg, VectorShape::new(shape.elem, lanes))? {
        return Err(internal_err(msg::VECTOR_BUILTIN_BAD_LANE_TYPE));
    }

    Ok(out.into())
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;
    use crate::error::CodegenError;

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

    fn f32_lit(v: f64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F32,
            HirExprKind::FloatLiteral(v),
        )
    }

    fn i32_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// `f32x4::select(mask, a, b)` — the mask is the integer-mask shape
    /// (`i32x4`), collapsed to `<4 x i1>` via `icmp ne 0` then fed to
    /// LLVM's `select`. The result must be the `f32x4` shape and the
    /// module must verify (a mask lane-count drift would trip the
    /// width guard).
    #[test]
    fn test_lower_select_mask_blend_verifies() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let mask_shape = f32x4.integer_mask();
        let select = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            f32x4.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: f32x4,
                    op: VectorOp::Select,
                },
                args: vec![
                    splat(mask_shape, i32_lit(-1)),
                    splat(f32x4, f32_lit(1.0)),
                    splat(f32x4, f32_lit(2.0)),
                ],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: f32x4.vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(select)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("select must compile");
        module.verify().expect("select IR must verify");
        let ir = module.ir_text();
        // A constant all-ones mask folds the `icmp ne` + `select` to the
        // chosen operand, so the surviving guarantee is that the lowering
        // verifies and yields the `<4 x float>` result type.
        assert!(
            ir.contains("<4 x float>"),
            "select must compile to a verifiable f32x4 result — IR:\n{ir}"
        );
    }

    /// `f32x4.shuffle(v, indices)` — `indices` must be a constant
    /// `<4 x i32>` vector for LLVM's `shufflevector`. The source vector
    /// `v` is a runtime parameter (a constant source would let LLVM's
    /// own constant folder collapse the whole shuffle away), so the
    /// emitted IR must retain a real `shufflevector` instruction and
    /// the module must verify.
    #[test]
    fn test_lower_shuffle_const_mask_emits_shufflevector() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let mask_shape = f32x4.integer_mask();
        let mask = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            mask_shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: mask_shape,
                    op: VectorOp::LiteralConstruct,
                },
                args: vec![i32_lit(3), i32_lit(2), i32_lit(1), i32_lit(0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let v_param = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            f32x4.vec(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let shuffle = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            f32x4.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: f32x4,
                    op: VectorOp::Shuffle,
                },
                args: vec![v_param, mask],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![axle_hir::program::HirParameter {
                id: ParamId::new(0),
                name: "v".into(),
                ty: f32x4.vec(),
                ..Default::default()
            }],
            return_type: f32x4.vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(shuffle)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("shuffle must compile");
        module.verify().expect("shuffle IR must verify");
        let ir = module.ir_text();
        assert!(
            ir.contains("shufflevector"),
            "shuffle must lower to LLVM's shufflevector instruction — IR:\n{ir}"
        );
        assert!(
            ir.contains("<4 x i32> <i32 3, i32 2, i32 1, i32 0>"),
            "the const index mask must appear verbatim in the shufflevector — IR:\n{ir}"
        );
    }

    /// `shuffle`'s index argument reaching codegen as a non-vector value
    /// is a sema↔codegen drift (sema's E0716 enforces the shape
    /// upstream). Codegen must refuse with a typed internal error
    /// instead of mis-lowering the mask.
    #[test]
    fn test_lower_shuffle_non_vector_mask_returns_internal_err() {
        use crate::error::CodegenError;

        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let shuffle = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            f32x4.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape: f32x4,
                    op: VectorOp::Shuffle,
                },
                // `i32_lit` is a scalar, not a vector — the mask sema
                // would have rejected upstream (E0716).
                args: vec![splat(f32x4, f32_lit(9.0)), i32_lit(0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: f32x4.vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(shuffle)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("a non-vector shuffle mask must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }

    fn op_call(ty: HirType, shape: VectorShape, op: VectorOp, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// The vector parameter `v`, read as the first operand of a blend.
    fn vec_param(shape: VectorShape) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    fn vec_param_def(shape: VectorShape) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "v".into(),
            ty: shape.vec(),
            ..Default::default()
        }
    }

    /// `fn f(params) : <body type> { return body; }` as a one-function program.
    fn program_returning(body: HirExpr, params: Vec<HirParameter>) -> HirProgram {
        let ret = body.ty.clone();
        let mut hir = HirProgram::new();
        hir.push_function(HirFunction {
            name: "f".into(),
            params,
            return_type: ret,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(body)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        hir
    }

    fn compile_ir(body: HirExpr, params: Vec<HirParameter>) -> String {
        let hir = program_returning(body, params);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "blend").expect("blend must compile");
        module.verify().expect("blend IR must verify");
        module.ir_text()
    }

    fn errors_of(body: HirExpr) -> Vec<CodegenError> {
        let hir = program_returning(body, vec![]);
        let ctx = Context::new();
        compile_hir_to_module(&hir, &ctx, "blend_refused")
            .expect_err("a malformed blend must be refused")
    }

    fn is_internal(errs: &[CodegenError]) -> bool {
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. }))
    }

    /// A zero mask selects no lane of the first operand, so the blend takes the
    /// second operand in every lane.
    #[test]
    fn test_lower_select_zero_mask_takes_the_second_operand() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let body = op_call(
            f32x4.vec(),
            f32x4,
            VectorOp::Select,
            vec![
                splat(f32x4.integer_mask(), i32_lit(0)),
                splat(f32x4, f32_lit(1.0)),
                splat(f32x4, f32_lit(2.0)),
            ],
        );
        let ir = compile_ir(body, vec![]);
        assert!(ir.contains("float 2.000000e+00"), "IR was:\n{ir}");
        assert!(!ir.contains("float 1.000000e+00"), "IR was:\n{ir}");
    }

    /// An all-ones mask selects every lane of the first operand.
    #[test]
    fn test_lower_select_all_ones_mask_takes_the_first_operand() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let body = op_call(
            f32x4.vec(),
            f32x4,
            VectorOp::Select,
            vec![
                splat(f32x4.integer_mask(), i32_lit(-1)),
                splat(f32x4, f32_lit(1.0)),
                splat(f32x4, f32_lit(2.0)),
            ],
        );
        let ir = compile_ir(body, vec![]);
        assert!(ir.contains("float 1.000000e+00"), "IR was:\n{ir}");
        assert!(!ir.contains("float 2.000000e+00"), "IR was:\n{ir}");
    }

    #[test]
    fn test_lower_select_with_two_operands_returns_internal_err() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let body = op_call(
            f32x4.vec(),
            f32x4,
            VectorOp::Select,
            vec![
                splat(f32x4.integer_mask(), i32_lit(-1)),
                splat(f32x4, f32_lit(1.0)),
            ],
        );
        let errs = errors_of(body);
        assert!(
            is_internal(&errs),
            "expected a typed internal error, got {errs:?}"
        );
    }

    #[test]
    fn test_lower_shuffle_with_one_operand_returns_internal_err() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let body = op_call(
            f32x4.vec(),
            f32x4,
            VectorOp::Shuffle,
            vec![splat(f32x4, f32_lit(9.0))],
        );
        let errs = errors_of(body);
        assert!(
            is_internal(&errs),
            "expected a typed internal error, got {errs:?}"
        );
    }

    /// A permute's result has as many lanes as its mask, whatever the source's
    /// lane count.
    #[test]
    fn test_lower_permute_narrows_to_its_mask_lane_count() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let f32x2 = VectorShape::new(VectorElem::F32, 2);
        let mask = op_call(
            f32x2.integer_mask().vec(),
            f32x2.integer_mask(),
            VectorOp::LiteralConstruct,
            vec![i32_lit(3), i32_lit(1)],
        );
        let body = op_call(
            f32x2.vec(),
            f32x4,
            VectorOp::Permute { lanes: 2 },
            vec![vec_param(f32x4), mask],
        );
        let ir = compile_ir(body, vec![vec_param_def(f32x4)]);
        assert!(ir.contains("<2 x i32> <i32 3, i32 1>"), "IR was:\n{ir}");
        assert!(ir.contains("ret <2 x float>"), "IR was:\n{ir}");
    }

    /// With two sources, a mask index past the first source reads the second.
    #[test]
    fn test_lower_permute_two_sources_reads_the_second_operand() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let f32x2 = VectorShape::new(VectorElem::F32, 2);
        let mask = op_call(
            f32x2.integer_mask().vec(),
            f32x2.integer_mask(),
            VectorOp::LiteralConstruct,
            vec![i32_lit(0), i32_lit(4)],
        );
        let body = op_call(
            f32x2.vec(),
            f32x4,
            VectorOp::Permute { lanes: 2 },
            vec![vec_param(f32x4), splat(f32x4, f32_lit(2.0)), mask],
        );
        let ir = compile_ir(body, vec![vec_param_def(f32x4)]);
        assert!(
            ir.contains("float 2.000000e+00"),
            "the second source must reach the shuffle:\n{ir}"
        );
        assert!(ir.contains("<2 x i32> <i32 0, i32 4>"), "IR was:\n{ir}");
    }

    #[test]
    fn test_lower_permute_with_one_operand_returns_internal_err() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let f32x2 = VectorShape::new(VectorElem::F32, 2);
        let body = op_call(
            f32x2.vec(),
            f32x4,
            VectorOp::Permute { lanes: 2 },
            vec![splat(f32x4, f32_lit(1.0))],
        );
        let errs = errors_of(body);
        assert!(
            is_internal(&errs),
            "expected a typed internal error, got {errs:?}"
        );
    }
}
