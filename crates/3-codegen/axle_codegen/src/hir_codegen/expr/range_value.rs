//! Lowering of `Range<T>` as a value.
//!
//! `a..b` / `a..=b` materialises a `{ T start, T end, i1 inclusive }`
//! struct so bare range expressions (`let r = 0..10;`, range-as-arg,
//! etc.) compile into real SSA values. The optimised
//! `for x of (lo..hi)` path in `loops::for_of_range` reads `lo` /
//! `hi` straight off the HIR and never materialises this struct;
//! every other Range usage flows through here.
//!
//! Const-fold path emits a `const_named_struct` when all three
//! fields are LLVM constants, which skips the alloca + 3 stores +
//! load round-trip a `0..10` literal would otherwise pay at -O0.

use super::numeric;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::types::StructType;
use inkwell::values::BasicValueEnum;
use inkwell::values::IntValue;

/// `a..b` / `a..=b` — emit a `{ T start, T end, i1 inclusive }`
/// struct value. The element type is peeled from `range_ty`'s
/// `Range(elem)` payload (stamped by sema) here rather than in the
/// dispatcher, keeping the dispatcher a pure router.
pub(in crate::hir_codegen) fn range_binary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lo: &HirExpr,
    hi: &HirExpr,
    inclusive: bool,
    range_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_ty = range_ty
        .range_elem()
        .ok_or_else(|| internal_err(msg::RANGE_BINARY_NON_RANGE_TYPE))?;
    let elem_ll = cg.mcg.type_mapper.map(elem_ty)?;
    let bool_ll = cg.context.bool_type().as_basic_type_enum();
    let struct_ty = cg.context.struct_type(&[elem_ll, elem_ll, bool_ll], false);

    let lo_v = cg.lower_expr(lo)?;
    let lo_v = numeric::coerce_numeric(cg, lo_v, elem_ty)?;
    let hi_v = cg.lower_expr(hi)?;
    let hi_v = numeric::coerce_numeric(cg, hi_v, elem_ty)?;
    let inc_v = cg.const_bool(inclusive);

    // Const-fold path: when both bounds are LLVM constants (which is
    // the case for `0..10`, `K..M` with `let K : i32 = …` already
    // promoted to SSA, etc.), build the result as a `const_named_struct`
    // directly. Skips the alloca + 3 stores + load round-trip — at -O0
    // that's IR we don't have to emit, at -O1 mem2reg would dissolve
    // it anyway. Falls through to the runtime path when either bound
    // depends on a runtime value (function arg, loop var, …).
    if let Some(folded) = try_const_range(struct_ty, lo_v, hi_v, inc_v) {
        return Ok(folded);
    }

    // Spill into an entry-block alloca, GEP each field, store, load
    // the whole struct as the result value. Same shape as
    // `aggregates::tuple_init`.
    let alloca = cg.build_entry_alloca(struct_ty.as_basic_type_enum(), labels::LL_RANGE_ALLOCA)?;
    let f0 = cg
        .ir()
        .struct_gep(struct_ty, alloca, 0, labels::LL_RANGE_START)?;
    cg.ir().store(f0, lo_v)?;
    let f1 = cg
        .ir()
        .struct_gep(struct_ty, alloca, 1, labels::LL_RANGE_END)?;
    cg.ir().store(f1, hi_v)?;
    let f2 = cg
        .ir()
        .struct_gep(struct_ty, alloca, 2, labels::LL_RANGE_INCL)?;
    cg.ir().store(f2, inc_v)?;

    cg.ir()
        .load(
            struct_ty.as_basic_type_enum(),
            alloca,
            labels::LL_RANGE_LOAD,
        )
        .map_err(|_| internal_err(msg::RANGE_STRUCT_LOAD_FAILED))
}

/// Returns a folded `Range<T>` const struct value when all three
/// fields are LLVM constants. Reuses the exact `struct_ty` the runtime
/// path built (`{ T, T, i1 }`), so the const and runtime layouts cannot
/// drift and consumers (loop lowering, function args carrying a
/// `Range<T>`) see the same shape either way. Returns `None` when any
/// field is a non-const SSA value; the caller then runs the
/// alloca/store/load fallback.
fn try_const_range<'ctx>(
    struct_ty: StructType<'ctx>,
    lo: BasicValueEnum<'ctx>,
    hi: BasicValueEnum<'ctx>,
    inc: IntValue<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    let lo_const = is_basic_const(lo)?;
    let hi_const = is_basic_const(hi)?;
    if !inc.is_const() {
        return None;
    }
    let s = struct_ty.const_named_struct(&[lo_const, hi_const, inc.into()]);
    Some(s.into())
}

fn is_basic_const(v: BasicValueEnum<'_>) -> Option<BasicValueEnum<'_>> {
    match v {
        BasicValueEnum::IntValue(i) if i.is_const() => Some(v),
        BasicValueEnum::FloatValue(f) if f.is_const() => Some(v),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram,
        HirRangeBinary, HirStmt, HirStmtKind, HirType, ParamId,
    };
    use inkwell::context::Context;

    fn sp() -> Span {
        Span::dummy()
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn range_expr(lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: Default::default(),
            }),
        )
    }

    fn compile(f: HirFunction, name: &str) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, name).expect("range must compile");
        module.verify().expect("range IR must verify");
        module.print_to_string().to_string()
    }

    /// Both bounds are LLVM constants — `range_binary` must take the
    /// const-fold path and emit a `const_named_struct` result rather
    /// than the alloca/GEP/store/load round-trip: no `alloca` should
    /// appear anywhere in the function.
    #[test]
    fn test_range_binary_const_bounds_folds_to_const_struct_no_alloca() {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Range(Box::new(HirType::I32)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(range_expr(int_lit(0), int_lit(10), false))),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let ir = compile(f, "range_const");
        assert!(
            !ir.contains("alloca"),
            "two constant bounds must const-fold to a struct literal, no spill:\n{ir}"
        );
        assert!(
            ir.contains("{ i32, i32, i1 } { i32 0, i32 10, i1 false }"),
            "the folded value must be the exclusive [0, 10) struct literal:\n{ir}"
        );
    }

    /// `0..=10` (inclusive) must fold with the `i1 true` flag — the
    /// counterpart to the exclusive-range test above, locking that
    /// `inclusive` actually reaches the third struct field.
    #[test]
    fn test_range_binary_inclusive_const_bounds_sets_incl_flag_true() {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Range(Box::new(HirType::I32)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(range_expr(int_lit(0), int_lit(10), true))),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let ir = compile(f, "range_const_incl");
        assert!(
            ir.contains("{ i32, i32, i1 } { i32 0, i32 10, i1 true }"),
            "`0..=10` must fold with the inclusive flag set:\n{ir}"
        );
    }

    /// A runtime-dependent bound (a function parameter) is not an LLVM
    /// constant, so `range_binary` must fall through to the
    /// alloca+GEP+store+load path — locks the three field labels and
    /// the final struct reload.
    #[test]
    fn test_range_binary_runtime_bound_spills_through_entry_alloca() {
        let hi_param = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let f = HirFunction {
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "n".into(),
                ty: HirType::I32,
                ..Default::default()
            }],
            return_type: HirType::Range(Box::new(HirType::I32)),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(range_expr(int_lit(0), hi_param, false))),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let ir = compile(f, "range_runtime");
        assert!(
            ir.contains("range.tmp = alloca"),
            "a runtime-dependent bound must spill into the entry alloca:\n{ir}"
        );
        assert!(
            ir.contains("range.start") && ir.contains("range.end") && ir.contains("range.incl"),
            "each field must be GEP'd through its dedicated label:\n{ir}"
        );
        assert!(
            ir.contains("range.load = load"),
            "the struct must be loaded back as the result value:\n{ir}"
        );
    }

    /// A `range_ty` whose payload is not `Range(_)` is a sema↔codegen
    /// drift (sema always stamps a bare `Range` on a `RangeBinary`
    /// expression). Must surface a typed internal error instead of
    /// panicking on the missing payload.
    #[test]
    fn test_range_binary_non_range_type_returns_internal_err() {
        use crate::error::CodegenError;

        // `expr.ty` set to `I32` instead of `Range(I32)` — the
        // sema↔codegen contract violation this guards against.
        let bad_range = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(int_lit(0)),
                hi: Box::new(int_lit(10)),
                signedness: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(bad_range)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        let ctx = Context::create();
        let errs = compile_hir_to_module(&hir, &ctx, "range_bad_ty")
            .expect_err("a non-Range expr.ty on RangeBinary must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }
}
