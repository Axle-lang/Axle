//! Horizontal reductions: `Sum` / `Max` / `Min`.
//!
//! A float reduction is the fixed halving tree the language defines it by
//! (`axle_codegen_llvm_kernel::horizontal`): the same bits on every target, log2 of
//! the lane count steps, and the scalar `max` / `min` rule at each pair. An
//! integer reduction is the `llvm.vector.reduce.*` intrinsic: integer `+`,
//! `max` and `min` are associative, so any order the back end picks is exact.

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::horizontal::LaneFold;
use axle_codegen_llvm_kernel::ir::{Value, Vector};

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::fast_math;
use crate::vector_builtins::{call_intrinsic, vec_llvm_ty, ProgramCodegen};

/// Fold a float bundle by the halving tree, every step carrying the function's
/// fast-math flags: under `@float(fast)` LLVM may then re-associate the tree
/// further, which that mode allows.
fn fold_float_lanes<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Vector<'ctx>,
    fold: LaneFold,
    label: &str,
) -> Result<Value<'ctx>, CodegenError> {
    let flags = fast_math::flags_for(cg.current_fp_mode());

    cg.ir()
        .fold_lanes(v, fold, flags, label)
        .map_err(Into::into)
}

/// `v.sum()` — the halving tree of `+` on float lanes, `llvm.vector.reduce.add`
/// on integer lanes.
pub(in crate::vector_builtins) fn lower_sum<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let v = downcast::expect_vector(cg.lower_expr(&args[0])?, msg::VEC_SUM_OPERAND_IS_A_VECTOR)?;

    match lane_class(shape) {
        LaneClass::Float => fold_float_lanes(cg, v, LaneFold::Add, labels::LL_VEC_REDUCE_FADD),
        LaneClass::Integer => {
            let vec_ty = vec_llvm_ty(cg, shape)?;
            let intrinsic = labels::ll_reduce_iadd_intrinsic(shape.lanes, shape.elem.bit_tag());
            let call_args = CallArgs::new().and(v);

            let site = call_intrinsic(
                cg,
                &intrinsic,
                &call_args,
                vec_ty.element(),
                labels::LL_VEC_REDUCE_IADD,
            )?;

            downcast::call_site_basic(site)
                .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
        }
    }
}

/// Which end of the lane range a horizontal `max` / `min` reduction asks for.
///
/// Named rather than positional because the answer decides two things that
/// must agree — the fold or the LLVM intrinsic, and the SSA label — and a
/// `bool` reaching them reads as `true` at the call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::vector_builtins) enum Extremum {
    Max,
    Min,
}

impl Extremum {
    /// The pairwise step a float reduction toward this end folds with.
    pub(in crate::vector_builtins) fn lane_fold(self) -> LaneFold {
        match self {
            Extremum::Max => LaneFold::Max,
            Extremum::Min => LaneFold::Min,
        }
    }
}

/// Whether a reduced lane is a float or an integer, which picks between the
/// fixed tree and the intrinsic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaneClass {
    Float,
    Integer,
}

fn lane_class(shape: VectorShape) -> LaneClass {
    match shape.elem.is_float() {
        true => LaneClass::Float,
        false => LaneClass::Integer,
    }
}

/// `v.max()` / `v.min()` — horizontal reduction to the lane scalar.
/// Float lanes: the halving tree of `a > b ? a : b` (or `<`). Signed integer
/// lanes: `llvm.vector.reduce.smax/smin.vNiM`; unsigned lanes (`u8x16`, …):
/// `umax/umin` — the lane signedness picks the opcode.
pub(in crate::vector_builtins) fn lower_reduce_minmax<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    end: Extremum,
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let v = downcast::expect_vector(
        cg.lower_expr(&args[0])?,
        msg::VEC_REDUCE_MIN_MAX_OPERAND_IS_A_VECTOR,
    )?;
    let lane = lane_class(shape);
    let label = minmax_label(lane, end);

    if lane == LaneClass::Float {
        return fold_float_lanes(cg, v, end.lane_fold(), label);
    }

    let vec_ty = vec_llvm_ty(cg, shape)?;
    let scalar_tag = shape.elem.bit_tag();
    let intrinsic = match (shape.elem.is_signed(), end) {
        (true, Extremum::Max) => labels::ll_reduce_smax_intrinsic(shape.lanes, scalar_tag),
        (true, Extremum::Min) => labels::ll_reduce_smin_intrinsic(shape.lanes, scalar_tag),
        (false, Extremum::Max) => labels::ll_reduce_umax_intrinsic(shape.lanes, scalar_tag),
        (false, Extremum::Min) => labels::ll_reduce_umin_intrinsic(shape.lanes, scalar_tag),
    };

    let call_args = CallArgs::new().and(v);

    let site = call_intrinsic(cg, &intrinsic, &call_args, vec_ty.element(), label)?;

    downcast::call_site_basic(site).ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))
}

/// The name the reduction's result carries in the emitted IR.
///
/// Keyed on the lane kind as well as the end, for the reason
/// `LL_VEC_REDUCE_IADD` exists beside `LL_VEC_REDUCE_FADD`: an integer
/// reduction named `fmax` tells a reader of a dump — and every IR-shape guard
/// that anchors on the name — that the lane is a float. Which opcode reaches
/// the end needs one more fact still, an integer lane's signedness, which is
/// why the intrinsic is a separate match and not this one.
fn minmax_label(lane: LaneClass, end: Extremum) -> &'static str {
    match (lane, end) {
        (LaneClass::Float, Extremum::Max) => labels::LL_VEC_REDUCE_FMAX,
        (LaneClass::Float, Extremum::Min) => labels::LL_VEC_REDUCE_FMIN,
        (LaneClass::Integer, Extremum::Max) => labels::LL_VEC_REDUCE_IMAX,
        (LaneClass::Integer, Extremum::Min) => labels::LL_VEC_REDUCE_IMIN,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::program::HirParameter;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use super::{minmax_label, Extremum, LaneClass};
    use crate::{compile_hir_to_module, labels};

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

    fn scalar_lit(elem: VectorElem, v: i128) -> HirExpr {
        if elem.is_float() {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::FloatLiteral(v as f64),
            )
        } else {
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                elem.to_hir_type(),
                HirExprKind::IntLiteral(v),
            )
        }
    }

    /// `v.<op>()` over the function's vector parameter: a value the builder
    /// cannot fold, so every step of the reduction stays an instruction.
    fn reduce_call(shape: VectorShape, op: VectorOp) -> HirExpr {
        let operand = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.vec(),
            HirExprKind::Param(ParamId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.elem.to_hir_type(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args: vec![operand],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A reduction of a splatted constant folds away entirely, as it must: the
    /// tree is built of instructions the builder folds on constant operands.
    #[test]
    fn test_lower_sum_of_a_constant_splat_folds_to_a_constant() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.elem.to_hir_type(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Sum,
                },
                args: vec![splat(shape, scalar_lit(shape.elem, 2))],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let ir = compile_body(shape, call, "sum_constant");
        assert!(ir.contains("ret float 8.000000e+00"), "{ir}");
    }

    /// The lines of `ir` emitting `opcode` on a vector, whatever fast-math
    /// flags the function's mode stamps between the two.
    fn vector_ops(ir: &str, opcode: &str) -> usize {
        ir.lines()
            .filter(|line| line.contains(&format!("= {opcode} ")) && line.contains(" <"))
            .count()
    }

    fn compile(shape: VectorShape, op: VectorOp, name: &str) -> String {
        compile_body(shape, reduce_call(shape, op), name)
    }

    fn compile_body(shape: VectorShape, body: HirExpr, name: &str) -> String {
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "v".into(),
                ty: shape.vec(),
                ..Default::default()
            }],
            return_type: shape.elem.to_hir_type(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(body)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, name).expect("reduce must compile");
        module.verify().expect("reduce IR must verify");
        module.ir_text()
    }

    /// `f32x8.sum()` is the halving tree inline: three `fadd`s on halves, no
    /// runtime call and no `llvm.vector.reduce`.
    #[test]
    fn test_lower_sum_float_shape_emits_the_halving_tree_inline() {
        let shape = VectorShape::new(VectorElem::F32, 8);
        let ir = compile(shape, VectorOp::Sum, "sum_tree");
        assert_eq!(vector_ops(&ir, "fadd"), 3, "{ir}");
        assert_eq!(vector_ops(&ir, "shufflevector"), 6, "{ir}");
        assert!(!ir.contains("__axle_simd_reduce_"), "{ir}");
        assert!(!ir.contains("llvm.vector.reduce.fadd"), "{ir}");
    }

    /// A two-lane shape folds in one step, the same rule at every width.
    #[test]
    fn test_lower_sum_two_lane_float_shape_folds_in_one_step() {
        let shape = VectorShape::new(VectorElem::F32, 2);
        let ir = compile(shape, VectorOp::Sum, "sum_two");
        assert_eq!(vector_ops(&ir, "fadd"), 1, "{ir}");
        assert!(ir.contains("<1 x float>"), "{ir}");
    }

    /// Integer `sum()` is the plain `add` reduce, with no accumulator seed.
    #[test]
    fn test_lower_sum_integer_shape_emits_iadd_intrinsic() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let ir = compile(shape, VectorOp::Sum, "sum_int");
        assert!(
            ir.contains("@llvm.vector.reduce.add.v4i32("),
            "integer sum must lower to the plain add reduce, not fadd:\n{ir}"
        );
    }

    /// Signed-integer `max()` picks the `smax` reduce opcode.
    #[test]
    fn test_lower_reduce_max_signed_integer_emits_smax_intrinsic() {
        let shape = VectorShape::new(VectorElem::I32, 4);
        let ir = compile(shape, VectorOp::Max, "max_signed");
        assert!(
            ir.contains("@llvm.vector.reduce.smax.v4i32("),
            "a signed integer max must use smax:\n{ir}"
        );
        assert!(
            !ir.contains("umax"),
            "a signed shape must never emit the unsigned opcode:\n{ir}"
        );
    }

    /// Unsigned-integer `min()` picks the `umin` reduce opcode — the
    /// signedness-to-opcode mapping is the fact this test locks.
    #[test]
    fn test_lower_reduce_min_unsigned_integer_emits_umin_intrinsic() {
        let shape = VectorShape::new(VectorElem::U16, 8);
        let ir = compile(shape, VectorOp::Min, "min_unsigned");
        assert!(
            ir.contains("@llvm.vector.reduce.umin.v8i16("),
            "an unsigned integer min must use umin:\n{ir}"
        );
        assert!(
            !ir.contains("smin"),
            "an unsigned shape must never emit the signed opcode:\n{ir}"
        );
    }

    /// `f64x4.max()` is the tree of `a > b ? a : b`: ordered `ogt` compares
    /// and selects, never the `fmax` reduction whose NaN rule differs from the
    /// scalar `max`.
    #[test]
    fn test_lower_reduce_max_float_shape_is_the_scalar_rule_tree() {
        let shape = VectorShape::new(VectorElem::F64, 4);
        let ir = compile(shape, VectorOp::Max, "max_f64_tree");
        let ordered_greater = ir
            .lines()
            .filter(|line| line.contains("= fcmp") && line.contains(" ogt "))
            .count();
        assert_eq!(ordered_greater, 2, "{ir}");
        assert_eq!(vector_ops(&ir, "select"), 2, "{ir}");
        assert!(!ir.contains("llvm.vector.reduce.fmax"), "{ir}");
        assert!(!ir.contains("__axle_simd_reduce_"), "{ir}");
    }

    /// All four answers, because the label is picked from two facts: a label
    /// keyed on the end alone would name every integer reduction after a float.
    #[test]
    fn test_minmax_label_names_the_lane_kind_and_the_end() {
        assert_eq!(
            minmax_label(LaneClass::Float, Extremum::Max),
            labels::LL_VEC_REDUCE_FMAX
        );
        assert_eq!(
            minmax_label(LaneClass::Float, Extremum::Min),
            labels::LL_VEC_REDUCE_FMIN
        );
        assert_eq!(
            minmax_label(LaneClass::Integer, Extremum::Max),
            labels::LL_VEC_REDUCE_IMAX
        );
        assert_eq!(
            minmax_label(LaneClass::Integer, Extremum::Min),
            labels::LL_VEC_REDUCE_IMIN
        );
    }

    /// The four are distinct, which is the property that makes the label
    /// useful: two reductions sharing a spelling are two LLVM renames a guard
    /// anchored on the name cannot tell apart.
    #[test]
    fn test_minmax_labels_are_four_distinct_names() {
        let mut seen = vec![
            minmax_label(LaneClass::Float, Extremum::Max),
            minmax_label(LaneClass::Float, Extremum::Min),
            minmax_label(LaneClass::Integer, Extremum::Max),
            minmax_label(LaneClass::Integer, Extremum::Min),
        ];
        let authored = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), authored, "two ends share one label: {seen:?}");
    }
}
