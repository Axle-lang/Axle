//! Horizontal reductions: `Sum` / `Max` / `Min`.
//!
//! For each shape we either:
//! - call the multi-versioned runtime trampoline
//!   `__axle_simd_reduce_<op>_<elem>x<lanes>` when the shape has a
//!   [`RuntimeKernel`] and a float lane, or
//! - emit the inline `llvm.vector.reduce.*` intrinsic, which LLVM
//!   legalises per the compile-time `target-features` baseline.

use axle_common::abi::symbol;
use axle_hir_core::vector::{VectorOp, VectorShape};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{CallSite, Value, Vector};
use axle_codegen_llvm_kernel::types::VectorRepr;

use super::runtime_kernel::RuntimeKernel;
use super::{call_intrinsic, vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::fast_math;

/// Unwrap a reduction intrinsic/trampoline call to its scalar result and
/// stamp the function's fast-math flags on it — under `@float(fast)` this is what
/// turns an ordered `llvm.vector.reduce.fadd` into a tree (pairwise)
/// reduction (`reassoc`). A no-op for the integer reductions (an integer
/// instruction doesn't accept FMF).
fn finish_reduce<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    site: CallSite<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let basic = downcast::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    fast_math::apply_to_value(basic, cg.current_fp_mode());
    Ok(basic)
}

/// `v.sum()` — float lanes use `fadd` reduce (needs a `0.0` start
/// accumulator); integer lanes use `add` reduce (no start).
pub(super) fn lower_sum<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let v = downcast::expect_vector(cg.lower_expr(&args[0])?, msg::VEC_SUM_OPERAND_IS_A_VECTOR)?;
    let vec_ty = vec_llvm_ty(cg, shape)?;
    if RuntimeKernel::of(shape).is_some() && shape.elem.is_float() {
        return emit_runtime_reduce(
            cg,
            &ReduceInputs {
                shape,
                vec_ty,
                op: VectorOp::Sum,
                v,
            },
        );
    }

    let elem_ll = vec_ty.element();
    let scalar_tag = shape.elem.bit_tag();

    // A float reduction is ordered and so takes a start accumulator; an integer
    // one is associative and takes none. That is the whole difference.
    let (intrinsic, call_args, label) = if shape.elem.is_float() {
        let zero =
            downcast::expect_float_type(elem_ll, msg::VEC_FADD_REDUCE_ACCUMULATOR_LANE_IS_A_FLOAT)?
                .const_zero();
        (
            labels::ll_reduce_fadd_intrinsic(shape.lanes, scalar_tag),
            CallArgs::new().and(zero).and(v),
            labels::LL_VEC_REDUCE_FADD,
        )
    } else {
        (
            labels::ll_reduce_iadd_intrinsic(shape.lanes, scalar_tag),
            CallArgs::new().and(v),
            labels::LL_VEC_REDUCE_IADD,
        )
    };

    let site = call_intrinsic(cg, &intrinsic, &call_args, elem_ll, label)?;
    finish_reduce(cg, site)
}

/// Which end of the lane range a horizontal `max` / `min` reduction asks for.
///
/// Named rather than positional because the answer decides three things that
/// must agree — the trampoline symbol, the LLVM intrinsic and the SSA label —
/// and a `bool` reaching them reads as `true` at the call site.
/// It is also the one value the dispatcher's `VectorOp::Max` arm has to hand
/// over: [`Self::vector_op`] rebuilds the discriminant from it, so the two
/// spellings of the question cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Extremum {
    Max,
    Min,
}

/// Whether a reduced lane is a float or an integer, which picks the family of
/// intrinsic name a reduction is emitted under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaneClass {
    Float,
    Integer,
}

impl Extremum {
    /// The `VectorOp` discriminant naming this end, for the runtime
    /// trampoline's symbol.
    fn vector_op(self) -> VectorOp {
        match self {
            Extremum::Max => VectorOp::Max,
            Extremum::Min => VectorOp::Min,
        }
    }
}

/// `v.max()` / `v.min()` — horizontal reduction to the lane scalar.
/// Float lanes: `llvm.vector.reduce.fmax/fmin.vNfM` (or runtime
/// trampoline for the four wired shapes). Signed integer lanes:
/// `llvm.vector.reduce.smax/smin.vNiM`; unsigned lanes (`u8x16`, …):
/// `umax/umin` — the lane signedness picks the opcode.
pub(super) fn lower_reduce_minmax<'ctx, 'hir>(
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
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let op = end.vector_op();
    if RuntimeKernel::of(shape).is_some() && shape.elem.is_float() {
        return emit_runtime_reduce(
            cg,
            &ReduceInputs {
                shape,
                vec_ty,
                op,
                v,
            },
        );
    }

    let elem_ll = vec_ty.element();
    let scalar_tag = shape.elem.bit_tag();

    let lane = if shape.elem.is_float() {
        LaneClass::Float
    } else {
        LaneClass::Integer
    };
    let label = minmax_label(lane, end);
    let intrinsic = match (shape.elem.is_float(), shape.elem.is_signed(), end) {
        (true, _, Extremum::Max) => labels::ll_reduce_fmax_intrinsic(shape.lanes, scalar_tag),
        (true, _, Extremum::Min) => labels::ll_reduce_fmin_intrinsic(shape.lanes, scalar_tag),
        (false, true, Extremum::Max) => labels::ll_reduce_smax_intrinsic(shape.lanes, scalar_tag),
        (false, true, Extremum::Min) => labels::ll_reduce_smin_intrinsic(shape.lanes, scalar_tag),
        (false, false, Extremum::Max) => labels::ll_reduce_umax_intrinsic(shape.lanes, scalar_tag),
        (false, false, Extremum::Min) => labels::ll_reduce_umin_intrinsic(shape.lanes, scalar_tag),
    };

    let call_args = CallArgs::new().and(v);
    let site = call_intrinsic(cg, &intrinsic, &call_args, elem_ll, label)?;
    finish_reduce(cg, site)
}

/// The name the reduction's result carries in the emitted IR.
///
/// Keyed on the lane kind as well as the end, for the reason
/// `LL_VEC_REDUCE_IADD` exists beside `LL_VEC_REDUCE_FADD`: an integer
/// reduction named `fmax` tells a reader of a dump — and every IR-shape guard
/// that anchors on the name — that the lane is a float. Which opcode reaches
/// the end needs one more fact still, an integer lane's signedness, which is
/// why the intrinsic below is a separate match and not this one.
///
/// A free function so the four answers can be asked of it directly: the float
/// half is reachable only for a shape with no runtime kernel, so a sample
/// cannot put all four in one dump.
fn minmax_label(lane: LaneClass, end: Extremum) -> &'static str {
    match (lane, end) {
        (LaneClass::Float, Extremum::Max) => labels::LL_VEC_REDUCE_FMAX,
        (LaneClass::Float, Extremum::Min) => labels::LL_VEC_REDUCE_FMIN,
        (LaneClass::Integer, Extremum::Max) => labels::LL_VEC_REDUCE_IMAX,
        (LaneClass::Integer, Extremum::Min) => labels::LL_VEC_REDUCE_IMIN,
    }
}

/// The `(shape, llvm vector type, op-discriminant, input SSA value)` that
/// `emit_runtime_reduce` consumes, as one value.
struct ReduceInputs<'ctx> {
    shape: VectorShape,
    vec_ty: VectorRepr<'ctx>,
    op: VectorOp,
    v: Vector<'ctx>,
}

/// Emit a call to `__axle_simd_reduce_<op>_<elem>x<lanes>(in*, out*)`.
/// Spills the input vector to an alloca, allocates a scalar slot for
/// the result, calls the trampoline, loads back. The `op_tag` comes
/// from [`VectorOp::reduce_op_tag`] so adding a new reducer = one
/// match arm in `axle_hir_core::vector::VectorOp`.
fn emit_runtime_reduce<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inputs: &ReduceInputs<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    // Which trampoline: the op, the lane type and the lane count name one.
    let op_tag = inputs
        .op
        .reduce_op_tag()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_UNSUPPORTED_OP))?;
    let symbol =
        symbol::simd_reduce_symbol(op_tag, inputs.shape.elem.bit_tag(), inputs.shape.lanes);

    // It takes its operand and leaves its answer through memory, so both need a
    // slot. Both MUST be entry-block allocas: one emitted here would re-run on
    // every iteration of a hot loop and overflow the stack — `alloc/stack.rs`'s
    // `entry_slot` is the canonical idiom.
    let operand = cg.entry_slot(inputs.vec_ty.into(), labels::LL_VEC_REDUCE_IN)?;
    let answer = cg.entry_slot(inputs.vec_ty.element(), labels::LL_VEC_REDUCE_OUT)?;
    cg.ir().store_at(operand, inputs.v)?;

    // Call it, then read the answer back out of its slot.
    let args = CallArgs::new().and(operand.ptr()).and(answer.ptr());
    let signature = args.fn_type_void(cg.types())?;
    let trampoline = cg.declare_shaped_fn(&symbol, signature)?;
    cg.ir().call(trampoline, &args, labels::LL_NOOP)?;
    cg.ir()
        .load_at(answer, labels::LL_VEC_REDUCE_OUT)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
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

    fn reduce_call(shape: VectorShape, op: VectorOp) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shape.elem.to_hir_type(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args: vec![splat(shape, scalar_lit(shape.elem, 2))],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn compile(shape: VectorShape, op: VectorOp, name: &str) -> String {
        let f = HirFunction {
            name: "f".into(),
            return_type: shape.elem.to_hir_type(),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(reduce_call(shape, op))),
                    sp(),
                )],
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

    /// `f32x4.sum()` is one of the shapes wired to
    /// `SIMD_DISPATCH_SHAPES` — must route through the runtime
    /// trampoline, not the inline `fadd` reduce intrinsic.
    #[test]
    fn test_lower_sum_registered_float_shape_emits_runtime_trampoline_call() {
        let shape = VectorShape::new(VectorElem::F32, 4);
        let ir = compile(shape, VectorOp::Sum, "sum_runtime");
        assert!(
            ir.contains("call void @__axle_simd_reduce_fadd_f32x4"),
            "sum on a registered float shape must call the fadd trampoline:\n{ir}"
        );
        assert!(
            !ir.contains("llvm.vector.reduce.fadd"),
            "the runtime-trampoline path must not also emit the inline reduce intrinsic:\n{ir}"
        );
    }

    /// `f32x2` has no registered runtime kernel — falls back to
    /// `llvm.vector.reduce.fadd.v2f32`, seeded with a `0.0` accumulator.
    #[test]
    fn test_lower_sum_unregistered_float_shape_emits_fadd_intrinsic() {
        let shape = VectorShape::new(VectorElem::F32, 2);
        let ir = compile(shape, VectorOp::Sum, "sum_intrinsic");
        assert!(
            ir.contains("@llvm.vector.reduce.fadd.v2f32(float"),
            "an unregistered float shape must inline the fadd reduce:\n{ir}"
        );
        assert!(
            !ir.contains("__axle_simd_reduce_"),
            "no runtime trampoline symbol should appear for an unregistered shape:\n{ir}"
        );
    }

    /// Integer `sum()` never has a runtime kernel (only the four float
    /// shapes are wired) — always the plain `add` reduce, no
    /// accumulator seed.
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

    /// `f64x4.max()` is registered — locks the `fmax` trampoline symbol
    /// for the second wired element kind.
    #[test]
    fn test_lower_reduce_max_registered_f64_shape_uses_fmax_trampoline() {
        let shape = VectorShape::new(VectorElem::F64, 4);
        let ir = compile(shape, VectorOp::Max, "max_f64_runtime");
        assert!(
            ir.contains("call void @__axle_simd_reduce_fmax_f64x4"),
            "the f64x4 max trampoline symbol must be exact:\n{ir}"
        );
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

    /// An integer lane never answers to a float name, in either direction —
    /// stated as its own claim because it is the one a sample cannot make for
    /// the float half (those shapes route through the runtime kernel).
    #[test]
    fn test_no_integer_label_is_a_float_label() {
        for end in [Extremum::Max, Extremum::Min] {
            assert_ne!(
                minmax_label(LaneClass::Integer, end),
                minmax_label(LaneClass::Float, end)
            );
        }
    }
}
