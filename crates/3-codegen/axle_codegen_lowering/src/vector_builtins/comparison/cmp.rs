//! Lane-wise comparison lowerings (`Eq`, `Lt`, `Gt`).
//!
//! `a.eq(b)` / `a.lt(b)` / `a.gt(b)` emit an LLVM vector compare followed by a
//! sign-extension to the integer-mask lane width, so the result vector carries
//! `-1` (all-bits-set) in lanes where the relation holds and `0` elsewhere.
//! That shape is what [`super::mask::lower_movemask`] consumes via the MSB-pack
//! reduction and what `select` takes as its mask; the result is always an
//! integer-lane vector (`shape.integer_mask()`), so a float-lane compare yields
//! `i32xN` / `i64xN` — `sext` into a float vector type is illegal IR.
//!
//! Integer lanes use `icmp`: `eq`, or the ordered predicate whose reading is
//! the lane's own signedness (`slt` / `ult`, `sgt` / `ugt`), taken from the
//! shape sema resolved. Float lanes use the ordered `fcmp` (`oeq`, `olt`,
//! `ogt`): a NaN on either side answers false, so its mask lane is `0`.

use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::compare::{FloatCmp, IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::fast_math;
use crate::vector_builtins::{vec_llvm_ty, ProgramCodegen};

/// The relation a lane-wise comparison op asks of each lane pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::vector_builtins) enum LaneRelation {
    /// `a.eq(b)`.
    Equal,
    /// `a.lt(b)`.
    Less,
    /// `a.gt(b)`.
    Greater,
}

impl LaneRelation {
    fn label(self) -> &'static str {
        match self {
            LaneRelation::Equal => labels::LL_VEC_EQ,
            LaneRelation::Less => labels::LL_VEC_LT,
            LaneRelation::Greater => labels::LL_VEC_GT,
        }
    }

    fn float(self) -> FloatCmp {
        match self {
            LaneRelation::Equal => FloatCmp::Eq,
            LaneRelation::Less => FloatCmp::Lt,
            LaneRelation::Greater => FloatCmp::Gt,
        }
    }

    /// The integer predicate, with an ordering read the way `reading` says.
    /// Equality has no reading, so it ignores it.
    fn int(self, reading: Signedness) -> IntCmp {
        match self {
            LaneRelation::Equal => IntCmp::Eq,
            LaneRelation::Less => IntCmp::ordered(OrderRel::Lt, reading),
            LaneRelation::Greater => IntCmp::ordered(OrderRel::Gt, reading),
        }
    }
}

/// `a <relation> b` — `<lanes x elem>` × `<lanes x elem>` → integer-mask
/// `<lanes x int_elem>` (-1 where the relation holds, 0 elsewhere). The sext
/// destination is `shape.integer_mask()`, the shape sema stamps on the call
/// type, so a float-lane compare lands in the bit-equivalent integer vector.
pub(in crate::vector_builtins) fn lower_compare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    relation: LaneRelation,
) -> Result<Value<'ctx>, CodegenError> {
    let [lhs, rhs] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };
    let a = downcast::expect_vector(
        cg.lower_expr(lhs)?,
        msg::VEC_COMPARE_LHS_IS_A_VECTOR_OPERAND,
    )?;
    let b = downcast::expect_vector(
        cg.lower_expr(rhs)?,
        msg::VEC_COMPARE_RHS_IS_A_VECTOR_OPERAND,
    )?;
    let result_ty = vec_llvm_ty(cg, shape.integer_mask())?;
    let label = relation.label();
    let cmp = if shape.elem.is_float() {
        let c = cg
            .ir()
            .vector_float_compare(relation.float(), a, b, label)?;
        // Align the vector `fcmp` on the scalar path (`ops/cmp.rs`): under
        // `@float(fast)` its `nnan`/`ninf` flags fold NaN/Inf edge cases.
        fast_math::apply_to_value(c.into(), cg.current_fp_mode());
        c
    } else {
        let reading = Signedness::from_signed(shape.elem.is_signed());
        cg.ir()
            .vector_int_compare(relation.int(reading), a, b, label)?
    };
    let widened = cg.ir().int_s_extend(cmp, result_ty, label)?;
    Ok(widened.into())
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

    fn compare_call(shape: VectorShape, op: VectorOp, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            shape.integer_mask().vec(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::VectorBuiltin { shape, op },
                args,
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
        let eq = compare_call(
            shape,
            VectorOp::Eq,
            vec![splat(shape, scalar.clone()), splat(shape, scalar)],
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: shape.integer_mask().vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(eq)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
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

    /// Build `fn f(a : shape, b : shape) : mask { return a.<op>(b); }` and
    /// return its verified IR. Parameters keep the builder's constant folder
    /// from collapsing the compare, so the predicate stays visible.
    fn compare_ir(shape: VectorShape, op: VectorOp) -> String {
        let param = |i: u32| {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                shape.vec(),
                HirExprKind::Param(ParamId::new(i)),
            )
        };
        let call = compare_call(shape, op, vec![param(0), param(1)]);
        let params = (0..2)
            .map(|i| HirParameter {
                id: ParamId::new(i),
                name: format!("v{i}"),
                ty: shape.vec(),
                ..Default::default()
            })
            .collect();
        let f = HirFunction {
            name: "f".into(),
            params,
            return_type: shape.integer_mask().vec(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::new();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
        m.ir_text()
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

    /// A signed lane orders by its sign: `-1 < 1`.
    #[test]
    fn test_lower_lt_signed_lanes_emits_slt_then_sext() {
        let ir = compare_ir(VectorShape::new(VectorElem::I32, 8), VectorOp::Lt);
        assert!(ir.contains("icmp slt <8 x i32>"), "IR was:\n{ir}");
        assert!(ir.contains("sext <8 x i1>"), "IR was:\n{ir}");
        assert!(
            !ir.contains("icmp ult"),
            "a signed lane is not read unsigned; IR was:\n{ir}"
        );
    }

    /// The unsigned twin: `0xFFFFFFFF` is the largest `u32`, so the reading
    /// must be `ult` or `u32x8.lt` answers backwards on every lane with the
    /// top bit set.
    #[test]
    fn test_lower_lt_unsigned_lanes_emits_ult() {
        let ir = compare_ir(VectorShape::new(VectorElem::U32, 8), VectorOp::Lt);
        assert!(ir.contains("icmp ult <8 x i32>"), "IR was:\n{ir}");
        assert!(
            !ir.contains("icmp slt"),
            "an unsigned lane has no sign; IR was:\n{ir}"
        );
    }

    #[test]
    fn test_lower_gt_reads_the_lane_signedness() {
        let signed = compare_ir(VectorShape::new(VectorElem::I16, 16), VectorOp::Gt);
        assert!(signed.contains("icmp sgt <16 x i16>"), "IR was:\n{signed}");
        assert!(!signed.contains("icmp ugt"), "IR was:\n{signed}");
        let unsigned = compare_ir(VectorShape::new(VectorElem::U16, 16), VectorOp::Gt);
        assert!(
            unsigned.contains("icmp ugt <16 x i16>"),
            "IR was:\n{unsigned}"
        );
        assert!(!unsigned.contains("icmp sgt"), "IR was:\n{unsigned}");
    }

    /// Float lanes take the *ordered* predicate, so a NaN lane answers `0`,
    /// and the mask is widened into the bit-equivalent integer shape. The
    /// function's fast-math flags print between `fcmp` and the predicate, so
    /// the predicate is matched with its operand type.
    #[test]
    fn test_lower_lt_gt_float_lanes_emit_ordered_fcmp_into_integer_mask() {
        let f64x4 = VectorShape::new(VectorElem::F64, 4);
        let lt = compare_ir(f64x4, VectorOp::Lt);
        assert!(
            lt.contains("fcmp") && lt.contains("olt <4 x double>"),
            "IR was:\n{lt}"
        );
        assert!(
            lt.contains("sext <4 x i1>") && lt.contains("to <4 x i64>"),
            "IR was:\n{lt}"
        );
        assert!(
            !lt.contains("ult <4 x double>"),
            "a NaN lane must answer false; IR was:\n{lt}"
        );
        let gt = compare_ir(f64x4, VectorOp::Gt);
        assert!(
            gt.contains("fcmp") && gt.contains("ogt <4 x double>"),
            "IR was:\n{gt}"
        );
        assert!(!gt.contains("ugt <4 x double>"), "IR was:\n{gt}");
    }
}
