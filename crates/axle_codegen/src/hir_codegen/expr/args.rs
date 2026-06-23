//! Argument-vector lowering helpers.
//!
//! Several call-emission sites need the same step: lower each HIR
//! argument and collect the values into the `BasicMetadataValueEnum`
//! shape `Builder::build_call` expects. These free functions own that
//! loop so the sites stay a single `args::lower_args(cg, args)?` call.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::slot;
use crate::labels;
use axle_hir::{ArraySize, HirExpr, HirExprKind, HirType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

/// Lower a slice of HIR expression args into the
/// `BasicMetadataValueEnum` shape `Builder::build_call` expects.
/// Single allocation with `Vec::with_capacity` so repeated `push`
/// doesn't grow the vec.
pub(in crate::hir_codegen) fn lower_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(lower_arg(cg, a)?.into());
    }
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
    for a in args {
        out.push(lower_arg(cg, a)?.into());
    }
    Ok(out)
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
    if matches!(
        arg.ty,
        HirType::Array {
            size: ArraySize::Static(_),
            ..
        }
    ) {
        return array_arg_pointer(cg, arg);
    }
    let v = cg.lower_expr(arg)?;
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
                slot::LocalSlot::Alloca(p) => Ok(p.into()),
                slot::LocalSlot::Direct(v) => Ok(v),
            }
        }
        HirExprKind::Param(id) => {
            let s = cg.resolve_param(*id, ctx_hint::ADDR_OF)?;
            match s {
                slot::ParamSlot::Direct(v) => Ok(v),
                slot::ParamSlot::Alloca(p) => {
                    let ptr_ty = cg.opaque_ptr_type();
                    Ok(cg
                        .mcg
                        .builder
                        .build_load(ptr_ty, p, labels::LL_HEAP_PTR_LOAD)?)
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
