//! Lane-wise comparison lowerings (`Eq`).
//!
//! `a.eq(b)` emits an LLVM vector compare followed by a sign-extension
//! to the integer-mask lane width so the result vector carries `-1`
//! (all-bits-set) in matching lanes and `0` in non-matching lanes.
//! That shape is what [`super::mask::lower_movemask`] consumes via the
//! MSB-pack reduction; the result is always an integer-lane vector
//! (`shape.integer_mask()`), so a float-lane `f32xN.eq` yields `i32xN`
//! — `sext` into a float vector type is illegal IR.
//!
//! Integer lanes use `icmp eq`; float lanes use `fcmp oeq` (ordered:
//! both operands non-NaN). Either is followed by `sext <Nxi1>` to the
//! integer-mask lane width: for float lanes the bit-equivalent integer
//! shape (`f32xN` → `i32xN`, `f64xN` → `i64xN`); for integer lanes the
//! mask shape equals the operand shape.

use super::{vec_llvm_ty, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::fast_math;
use crate::labels;
use axle_codegen_kernel::expect_vector;
use axle_hir::{HirExpr, VectorShape};
use inkwell::values::BasicValueEnum;
use inkwell::{FloatPredicate, IntPredicate};

/// `a.eq(b)` — `<lanes x elem>` × `<lanes x elem>` → integer-mask
/// `<lanes x int_elem>` (-1 in matching lanes, 0 elsewhere). The sext
/// destination is `shape.integer_mask()` so a float-lane compare lands
/// in the bit-equivalent integer vector (sema stamps the same shape on
/// the call type, keeping both crates consistent); for an already
/// integer shape the mask shape equals `shape`.
pub(super) fn lower_eq<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }
    let a = expect_vector(cg.lower_expr(&args[0])?, "vec eq: lhs is a vector operand")?;
    let b = expect_vector(cg.lower_expr(&args[1])?, "vec eq: rhs is a vector operand")?;
    let result_ty = vec_llvm_ty(cg, shape.integer_mask())?;
    let cmp = if shape.elem.is_float() {
        let c = cg
            .mcg
            .builder
            .build_float_compare(FloatPredicate::OEQ, a, b, labels::LL_VEC_EQ)?;
        // Align the vector `fcmp` on the scalar path (`ops/cmp.rs`): under
        // `@fast` its `nnan`/`ninf` flags fold NaN/Inf edge cases.
        fast_math::apply_to_value(c.into(), cg.state.bindings.current_fp_mode);
        c
    } else {
        cg.mcg
            .builder
            .build_int_compare(IntPredicate::EQ, a, b, labels::LL_VEC_EQ)?
    };
    let widened = cg
        .mcg
        .builder
        .build_int_s_extend(cmp, result_ty, labels::LL_VEC_EQ)?;
    Ok(widened.into())
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType, VectorElem, VectorOp, VectorShape,
    };
    use inkwell::context::Context;

    fn splat(shape: VectorShape, scalar: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Splat,
                },
                args: vec![scalar],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    /// Build `fn f() : <mask> { return shape.eq(splat(s), splat(s)); }`
    /// where the return type is the integer-mask shape codegen stamps,
    /// then compile + verify. A float-lane `eq` that `sext`ed into the
    /// float vector would make `module.verify()` reject the IR.
    fn compile_eq(shape: VectorShape, scalar: HirExpr) {
        let mask_shape = shape.integer_mask();
        let eq = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            mask_shape.vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin {
                    shape,
                    op: VectorOp::Eq,
                },
                args: vec![splat(shape, scalar.clone()), splat(shape, scalar)],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: mask_shape.vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(eq)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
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
    fn test_lower_eq_float_lanes_verifies_as_integer_mask() {
        let f32x4 = VectorShape::new(VectorElem::F32, 4);
        let scalar = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F32,
            HirExprKind::FloatLiteral(1.0),
        );
        compile_eq(f32x4, scalar);
    }

    #[test]
    fn test_lower_eq_integer_lanes_verifies_same_shape() {
        let i32x4 = VectorShape::new(VectorElem::I32, 4);
        let scalar = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        );
        compile_eq(i32x4, scalar);
    }
}
