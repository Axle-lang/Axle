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
use inkwell::values::BasicValueEnum;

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
    struct_ty: inkwell::types::StructType<'ctx>,
    lo: BasicValueEnum<'ctx>,
    hi: BasicValueEnum<'ctx>,
    inc: inkwell::values::IntValue<'ctx>,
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
