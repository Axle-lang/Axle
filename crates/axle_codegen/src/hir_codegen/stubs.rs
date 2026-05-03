//! Stubs for HIR variants whose runtime lowering is deferred.
//!
//! Grouping all `CodegenError::Unsupported` returns in one file keeps
//! the feature boundary explicit — each function listed here is a
//! known TODO, not a silent placeholder.

use super::ProgramCodegen;
use crate::error::{internal_err, unsupported, CodegenError};
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

// ── Feature descriptions — centralised so renaming or rewording
// a message happens in one place and tests that pattern-match on
// the diagnostic text stay in sync.

const FEATURE_ASYNC_BLOCK: &str =
    "async block — closure conversion for async bodies not yet implemented";
const FEATURE_IS_CHECK: &str = "is-check (RTTI) — vtable lowering not yet implemented";
const FEATURE_LAMBDA: &str = "lambda — closure lowering not yet implemented";

/// `a..b` / `a..=b` — emit a `{ T start, T end, i1 inclusive }`
/// struct value. Range<T> is a real value-carrying struct so bare
/// range expressions (`let r = 0..10;`, range as a function arg,
/// etc.) compile.
///
/// `for x of (lo..hi)` keeps its direct destructure path in
/// `loops::for_of_range` — that path never materialises the
/// struct because it can read `lo` / `hi` straight off the HIR.
/// Range-as-value flows through here.
pub(super) fn range_binary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lo: &HirExpr,
    hi: &HirExpr,
    inclusive: bool,
    elem_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_ll = cg.mcg.type_mapper.map(elem_ty)?;
    let bool_ll = cg.context.bool_type().as_basic_type_enum();
    let struct_ty = cg.context.struct_type(&[elem_ll, elem_ll, bool_ll], false);

    let lo_v = cg.lower_expr(lo)?;
    let lo_v = super::numeric::coerce_numeric(cg, lo_v, elem_ty)?;
    let hi_v = cg.lower_expr(hi)?;
    let hi_v = super::numeric::coerce_numeric(cg, hi_v, elem_ty)?;
    let inc_v = cg.const_bool(inclusive);

    // Const-fold path: when both bounds are LLVM constants (which is
    // the case for `0..10`, `K..M` with `let K : i32 = …` already
    // promoted to SSA, etc.), build the result as a `const_named_struct`
    // directly. Skips the alloca + 3 stores + load round-trip — at -O0
    // that's IR we don't have to emit, at -O1 mem2reg would dissolve
    // it anyway. Falls through to the runtime path when either bound
    // depends on a runtime value (function arg, loop var, …).
    if let Some(folded) = try_const_range(cg, lo_v, hi_v, inc_v) {
        return Ok(folded);
    }

    // Spill into an entry-block alloca, GEP each field, store, load
    // the whole struct as the result value. Same shape as
    // `aggregates::tuple_init`.
    let alloca = cg.build_entry_alloca(struct_ty.as_basic_type_enum(), labels::LL_RANGE_ALLOCA)?;
    let f0 = cg
        .mcg
        .builder
        .build_struct_gep(struct_ty, alloca, 0, labels::LL_RANGE_START)?;
    cg.mcg.builder.build_store(f0, lo_v)?;
    let f1 = cg
        .mcg
        .builder
        .build_struct_gep(struct_ty, alloca, 1, labels::LL_RANGE_END)?;
    cg.mcg.builder.build_store(f1, hi_v)?;
    let f2 = cg
        .mcg
        .builder
        .build_struct_gep(struct_ty, alloca, 2, labels::LL_RANGE_INCL)?;
    cg.mcg.builder.build_store(f2, inc_v)?;

    cg.mcg
        .builder
        .build_load(
            struct_ty.as_basic_type_enum(),
            alloca,
            labels::LL_RANGE_LOAD,
        )
        .map_err(|_| internal_err("Range struct load failed"))
}

/// Returns a folded `Range<T>` const struct value when all three
/// fields are LLVM constants. The struct type built here mirrors
/// the runtime path bit-for-bit, so consumers (loop lowering,
/// function args carrying a `Range<T>`) see the same shape either
/// way. Returns `None` when any field is a non-const SSA value;
/// the caller then runs the alloca/store/load fallback.
fn try_const_range<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    lo: BasicValueEnum<'ctx>,
    hi: BasicValueEnum<'ctx>,
    inc: inkwell::values::IntValue<'ctx>,
) -> Option<BasicValueEnum<'ctx>> {
    let lo_const = is_basic_const(lo)?;
    let hi_const = is_basic_const(hi)?;
    if !inc.is_const() {
        return None;
    }
    let struct_ty = cg.context.struct_type(
        &[lo.get_type(), hi.get_type(), inc.get_type().into()],
        false,
    );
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

/// `async { block }` — async blocks not yet lowered. The thread-based
/// `spawn`/`await` MVP (see `concurrency.rs`) supports spawn on a
/// named function only; `async { ... }` would require closure
/// conversion to lift the block body into its own function. Kept
/// `Unsupported` until that work lands.
pub(super) fn async_block<'ctx, 'hir>(
    _cg: &mut ProgramCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_ASYNC_BLOCK))
}

/// `x is T` — RTTI not yet implemented. Returns `Unsupported` so
/// callers cannot silently depend on a wrong `false` result.
pub(super) fn type_check<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_IS_CHECK))
}

/// `LambdaId` — real lambda lowering walks `HirProgram.lambdas[id]`
/// and emits an LLVM function plus a closure struct.
pub(super) fn lambda<'ctx, 'hir>(
    _cg: &ProgramCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(unsupported(FEATURE_LAMBDA))
}
