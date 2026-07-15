//! Argument-vector lowering helpers.
//!
//! Several call-emission sites need the same step: lower each HIR
//! argument and collect the values into the `BasicMetadataValueEnum`
//! shape `Builder::build_call` expects. These free functions own that
//! loop so the sites stay a single `args::lower_args(cg, args)?` call.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::optimization::intrinsics::assume;
use crate::hir_codegen::slot;
use crate::labels;
use axle_hir::{HirExpr, HirExprKind};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};
use inkwell::IntPredicate;

/// Lower a slice of HIR expression args into the
/// `BasicMetadataValueEnum` shape `Builder::build_call` expects.
/// Single allocation with `Vec::with_capacity` so repeated `push`
/// doesn't grow the vec.
pub(in crate::hir_codegen) fn lower_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    push_lowered_args(cg, &mut out, args)?;
    Ok(out)
}

/// Variant that prepends one already-lowered value before the args —
/// typical for method calls where the receiver is supplied separately
/// and threaded as the first slot.
pub(in crate::hir_codegen) fn lower_args_prepended<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    first: BasicValueEnum<'ctx>,
    args: &[HirExpr],
) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len() + 1);
    out.push(first.into());
    push_lowered_args(cg, &mut out, args)?;
    Ok(out)
}

/// Lower each argument in `args` and append it to `out`. The single
/// owner of the per-argument lowering convention, so a future hook
/// (extra ABI shaping, a debug marker) lands in one place instead of
/// being duplicated across the two collection entry points. The caller
/// pre-`with_capacity`s `out` so this never regrows the vec.
fn push_lowered_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    out: &mut Vec<BasicMetadataValueEnum<'ctx>>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    for a in args {
        out.push(lower_arg(cg, a)?.into());
    }
    Ok(())
}

/// Lower a single argument, applying ABI shaping. Statically-sized
/// inline arrays (`T[N]`) are passed as opaque pointers to their
/// backing storage rather than aggregate values — see
/// [`crate::hir_codegen::types::HirTypeMapper::param_abi_type`] for the
/// rationale. Without this, the by-value path would force a full
/// `[N x T]` SSA load at every call site and LLVM legalisation would
/// expand it into one scalar load per element.
fn lower_arg<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if arg.ty.is_static_array() {
        return array_arg_pointer(cg, arg);
    }
    let v = cg.lower_expr(arg)?;
    assume_nonneg_if_stamped(cg, arg, v)?;
    // An enum-typed argument must reach the callee in the wrapper-struct
    // shape the parameter declares. A nullary variant literal lowers to
    // the bare tag, so lift it to `%T.<Enum>` (a no-op when the value is
    // already the loaded struct). Without this the call's argument type
    // disagrees with the signature, which the stdlib bitcode merge
    // rejects on re-parse. The "is this an enum boundary?" decision is
    // the single `coerce_enum_boundary` helper, shared with the return
    // slot, so the guard is not re-spelled per boundary.
    // A `T | null` parameter is fed the right representation upstream:
    // sema wraps a widening argument in a `NullableWrap` cast (see
    // `calls::signature`), and an already-nullable argument arrives in
    // the target shape. So no nullable boundary coercion is needed here.
    crate::hir_codegen::aggregates::coerce_enum_boundary(cg, &arg.ty, v)
}

/// When sema's `range` analysis proved this integer argument `>= 0`
/// (`nonneg_values`), emit `assume(arg >= 0)` right before the call. After
/// LLVM inlines an accessor like `ArrayList.get`, that fact dominates its
/// `index < 0` guard, so the guard — and the `T | null` it feeds — fold away.
/// A no-op for an unproven arg or a non-integer value: codegen reads the
/// stamped set and re-derives nothing (CONV-001).
fn assume_nonneg_if_stamped<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    if !cg.hir.nonneg_values.contains(&arg.id) {
        return Ok(());
    }
    let BasicValueEnum::IntValue(iv) = v else {
        return Ok(());
    };
    let zero = iv.get_type().const_zero();
    let nonneg = cg
        .ir()
        .int_compare(IntPredicate::SGE, iv, zero, labels::LL_IDX_NONNEG)?;
    assume::emit_assume(cg, nonneg)
}

/// Resolve the backing-storage pointer of a statically-sized array
/// argument. A variant unpacker on the addressing path: `Local` /
/// `Param` resolve their slot address directly, any other shape is
/// lowered and spilled to a fresh entry alloca so the callee receives
/// a pointer either way.
fn array_arg_pointer<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &arg.kind {
        HirExprKind::Local(id) => {
            let s = cg.resolve_local(*id, ctx_hint::ADDR_OF)?;
            match s {
                // A local array lives inline in its own alloca, so the
                // alloca address IS the array's backing storage — pass it
                // straight through. (Contrast the `Param::Alloca` arm
                // below, which must *load* a pointer.)
                slot::LocalSlot::Alloca(p) => Ok(p.into()),
                slot::LocalSlot::Direct(v) => Ok(v),
            }
        }
        HirExprKind::Param(id) => {
            let s = cg.resolve_param(*id, ctx_hint::ADDR_OF)?;
            match s {
                slot::ParamSlot::Direct(v) => Ok(v),
                // An array *parameter* was passed by pointer and then
                // spilled: the alloca holds the pointer, not the array.
                // We must load it — returning `p` (as the local arm does)
                // would hand the callee a pointer-to-pointer and every
                // GEP/read would land one indirection off, corrupting
                // memory. Do NOT "harmonise" this branch with the local one.
                slot::ParamSlot::Alloca(p) => {
                    let ptr_ty = cg.opaque_ptr_type();
                    Ok(cg.ir().load(ptr_ty, p, labels::LL_ARRAY_ARG_PTR_LOAD)?)
                }
            }
        }
        _ => {
            let v = cg.lower_expr(arg)?;
            let ty = v.get_type();
            Ok(cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?.into())
        }
    }
}
