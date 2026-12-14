//! Lowering of `Range<T>` as a value.
//!
//! `a..b` / `a..=b` materialises a `{ T start, T end, i1 inclusive }` struct so
//! bare range expressions (`let r = 0..10;`, a range argument) are real SSA
//! values. `for x of (lo..hi)` reads `lo` / `hi` straight off the HIR in
//! `loops::range` and never materialises this struct; every other use of a range
//! flows through here.
//!
//! When all three fields are LLVM constants the result is a constant struct,
//! which skips the alloca, stores and load a `0..10` literal would otherwise pay
//! at `-O0`.

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirRangeBinary;

use axle_codegen_llvm_kernel::ir::{Float, Int, Value};
use axle_codegen_llvm_kernel::types::{Packing, StructRepr};

use super::{numeric, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// Whether a range's upper bound belongs to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpperBound {
    /// `lo..=hi`.
    Inclusive,
    /// `lo..hi`.
    Exclusive,
}

impl UpperBound {
    /// The bound a stamped `inclusive` flag names, whether on a range
    /// expression or on a range pattern.
    pub(crate) fn from_inclusive(inclusive: bool) -> Self {
        if inclusive {
            Self::Inclusive
        } else {
            Self::Exclusive
        }
    }

    /// The bound `range` is written with.
    pub(crate) fn of(range: &HirRangeBinary) -> Self {
        Self::from_inclusive(range.inclusive)
    }
}

/// The three fields of a materialised `Range<T>`.
struct RangeFields<'ctx> {
    start: Value<'ctx>,
    end: Value<'ctx>,
    inclusive: Int<'ctx>,
}

/// Emits `a..b` / `a..=b` as a `{ T start, T end, i1 inclusive }` struct value.
/// The element type is the `Range(elem)` payload of `range_ty`, stamped by sema.
pub(crate) fn range_binary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    range: &HirRangeBinary,
    range_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let (lo, hi) = (&*range.lo, &*range.hi);
    let upper = UpperBound::of(range);
    let elem_ty = range_ty
        .range_elem()
        .ok_or_else(|| internal_err(msg::RANGE_BINARY_NON_RANGE_TYPE))?;
    let elem_ll = cg.mcg.type_mapper.map(elem_ty)?;
    let bool_ll = cg.ir().bool_type();
    let struct_ty = cg
        .types()
        .struct_of(&[elem_ll, elem_ll, bool_ll.into()], Packing::Padded);

    let lo_v = cg.lower_expr(lo)?;
    let lo_v = numeric::coerce_numeric(cg, lo_v, &lo.ty, elem_ty)?;
    let hi_v = cg.lower_expr(hi)?;
    let hi_v = numeric::coerce_numeric(cg, hi_v, &hi.ty, elem_ty)?;
    let inc_v = cg.const_bool(upper == UpperBound::Inclusive);

    // Both bounds constant (`0..10`, or `K..M` with `let K` already in SSA):
    // the struct is built directly; a runtime bound falls through.
    let fields = RangeFields {
        start: lo_v,
        end: hi_v,
        inclusive: inc_v.as_int(),
    };
    if let Some(folded) = try_const_range(struct_ty, &fields) {
        return Ok(folded);
    }

    // The shape of `aggregates::tuple_init`: spill into an entry-block alloca
    // and load the whole struct.
    let alloca = cg.entry_slot(struct_ty.into(), labels::LL_RANGE_ALLOCA)?;
    let f0 = cg
        .ir()
        .struct_gep(struct_ty, alloca.ptr(), 0, labels::LL_RANGE_START)?;
    cg.ir().store_at(f0, lo_v)?;
    let f1 = cg
        .ir()
        .struct_gep(struct_ty, alloca.ptr(), 1, labels::LL_RANGE_END)?;
    cg.ir().store_at(f1, hi_v)?;
    let f2 = cg
        .ir()
        .struct_gep(struct_ty, alloca.ptr(), 2, labels::LL_RANGE_INCL)?;
    cg.ir().store_at(f2, inc_v.as_int())?;

    cg.ir()
        .load_at(alloca, labels::LL_RANGE_LOAD)
        .map_err(|_| internal_err(msg::RANGE_STRUCT_LOAD_FAILED))
}

/// The folded `Range<T>` constant when all three fields are LLVM constants,
/// `None` otherwise, and `None` when the checked constant door refuses the
/// fields, so the runtime path builds the value. It reuses the `struct_ty` of the runtime path, so the
/// constant and runtime layouts cannot drift.
fn try_const_range<'ctx>(
    struct_ty: StructRepr<'ctx>,
    fields: &RangeFields<'ctx>,
) -> Option<Value<'ctx>> {
    let start = constant_value(fields.start)?;
    let end = constant_value(fields.end)?;
    if !fields.inclusive.is_const() {
        return None;
    }
    let folded = struct_ty
        .try_const_fields(&[start, end, fields.inclusive.into()])
        .ok()?;
    Some(folded.into())
}

/// `v` when it is an integer or float LLVM constant.
fn constant_value(v: Value<'_>) -> Option<Value<'_>> {
    let known = v.as_int().is_some_and(Int::is_const) || v.as_float().is_some_and(Float::is_const);
    known.then_some(v)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;

    use super::UpperBound;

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
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, name).expect("range must compile");
        module.verify().expect("range IR must verify");
        module.ir_text()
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
        let ctx = Context::new();
        let errs = compile_hir_to_module(&hir, &ctx, "range_bad_ty")
            .expect_err("a non-Range expr.ty on RangeBinary must be rejected");
        assert!(
            errs.iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "expected a typed internal error, got {errs:?}"
        );
    }

    fn float_lit(v: f64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::F64,
            HirExprKind::FloatLiteral(v),
        )
    }

    fn typed_range(elem: HirType, lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Range(Box::new(elem)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: Default::default(),
            }),
        )
    }

    fn n_param() -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "n".into(),
            ty: HirType::I32,
            ..Default::default()
        }
    }

    fn i32_param() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    fn range_fn(range: HirExpr, params: Vec<HirParameter>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            params,
            return_type: range.ty.clone(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(range)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        }
    }

    fn binary_range(inclusive: bool) -> HirRangeBinary {
        HirRangeBinary {
            inclusive,
            lo: Box::new(int_lit(0)),
            hi: Box::new(int_lit(10)),
            signedness: Default::default(),
        }
    }

    #[test]
    fn test_upper_bound_of_an_inclusive_range_is_inclusive() {
        assert_eq!(UpperBound::of(&binary_range(true)), UpperBound::Inclusive);
    }

    #[test]
    fn test_upper_bound_of_an_exclusive_range_is_exclusive() {
        assert_eq!(UpperBound::of(&binary_range(false)), UpperBound::Exclusive);
    }

    /// Folding needs both bounds constant, so a runtime start spills even when
    /// the end is a literal.
    #[test]
    fn test_range_binary_runtime_start_spills_with_a_constant_end() {
        let range = typed_range(HirType::I32, i32_param(), int_lit(10), false);
        let ir = compile(range_fn(range, vec![n_param()]), "range_runtime_start");
        assert!(
            ir.contains("range.tmp = alloca"),
            "a runtime start must spill into the entry alloca:\n{ir}"
        );
        assert!(
            ir.contains("range.load = load"),
            "the struct must be loaded back as the result value:\n{ir}"
        );
    }

    /// `constant_value` accepts float constants, so float bounds fold like
    /// integer ones.
    #[test]
    fn test_range_binary_float_const_bounds_fold_without_a_spill() {
        let range = typed_range(HirType::F64, float_lit(0.0), float_lit(1.5), false);
        let ir = compile(range_fn(range, vec![]), "range_float_const");
        assert!(
            !ir.contains("alloca"),
            "two float constants must fold to a struct literal:\n{ir}"
        );
        assert!(
            ir.contains("i1 false }"),
            "the folded float range must carry its exclusive flag:\n{ir}"
        );
    }

    /// The fields take the element type the range's payload names, not the
    /// type the bounds were written with.
    #[test]
    fn test_range_binary_fields_take_the_payload_element_type() {
        let range = typed_range(HirType::I64, int_lit(0), int_lit(10), false);
        let ir = compile(range_fn(range, vec![]), "range_i64_payload");
        assert!(
            ir.contains("{ i64, i64, i1 } { i64 0, i64 10, i1 false }"),
            "the i32 literals must widen to the i64 payload before folding:\n{ir}"
        );
    }
}
