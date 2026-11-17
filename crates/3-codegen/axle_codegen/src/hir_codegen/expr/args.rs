//! Argument lowering.
//!
//! Several call-emission sites lower each HIR argument and collect the values
//! into the [`CallArgs`] a call is emitted from. These functions own that loop,
//! so the sites stay a single `args::lower_args(...)?` call and the
//! per-argument bounds sema proved are announced from one place.

use axle_hir::{CallEffect, HirExpr, HirExprKind, ProvenRange};

use axle_codegen_kernel::bounds::{IntBounds, RangeAssumeLabels};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::optimization::intrinsics::assume;
use crate::hir_codegen::slot;
use crate::labels;

/// What an interval analysis proved about the arguments of one call site.
///
/// A `Call` node carries the proofs positionally on its [`CallEffect`], so they
/// travel with the node through inlining and monomorphisation. The other
/// argument-bearing sites (a constructor invocation, a `super(...)` chain) have
/// no carrier, a state distinct from "carrier present, nothing proved", so it is
/// its own variant rather than a synthesised empty effect.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) enum ArgProofs<'a> {
    /// Read positionally off the call node's stamped effect.
    Stamped(&'a CallEffect),
    /// No carrier at this site: nothing is proved about any argument.
    NoCarrier,
}

impl ArgProofs<'_> {
    /// What was proved about the argument at `index`.
    fn at(self, index: usize) -> ProvenRange {
        match self {
            ArgProofs::Stamped(e) => e.arg_range(index),
            ArgProofs::NoCarrier => ProvenRange::Unknown,
        }
    }
}

/// Lowers HIR argument expressions into the [`CallArgs`] a call is emitted from.
pub(in crate::hir_codegen) fn lower_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
) -> Result<CallArgs<'ctx>, CodegenError> {
    Ok(receiver_first_or_alone(
        None,
        lower_arg_values(cg, args, proofs)?,
    ))
}

/// [`lower_args`] with one already-lowered value first, typically a method
/// receiver supplied separately. It is not part of `args`, so the proof indices
/// still line up with the HIR list.
pub(in crate::hir_codegen) fn lower_args_prepended<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    first: Value<'ctx>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
) -> Result<CallArgs<'ctx>, CodegenError> {
    Ok(receiver_first_or_alone(
        Some(first),
        lower_arg_values(cg, args, proofs)?,
    ))
}

/// The evaluated arguments of a call whose receiver does not exist yet, so the
/// caller can place the receiver with [`receiver_first_or_alone`] after the
/// evaluation. An allocation evaluates its constructor's arguments before it
/// obtains the block, and an argument that raises then abandons nothing.
///
/// The one owner of the per-argument convention, shared by every entry point.
pub(in crate::hir_codegen) fn lower_arg_values<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let mut values = Vec::with_capacity(args.len());
    for (index, arg) in args.iter().enumerate() {
        values.push(lower_arg(cg, arg, proofs.at(index))?);
    }
    Ok(values)
}

/// The call list made of `receiver` (when there is one) followed by `values`.
pub(in crate::hir_codegen) fn receiver_first_or_alone<'ctx>(
    receiver: Option<Value<'ctx>>,
    values: Vec<Value<'ctx>>,
) -> CallArgs<'ctx> {
    let mut out = CallArgs::with_capacity(values.len() + 1);
    if let Some(receiver) = receiver {
        out.push(receiver);
    }
    out.extend(values);
    out
}

/// Lowers a single argument, applying ABI shaping: a static `T[N]` is passed as
/// an opaque pointer to its backing storage rather than an aggregate value (see
/// [`crate::hir_codegen::types::HirTypeMapper::param_abi_type`] for why).
fn lower_arg<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
    range: ProvenRange,
) -> Result<Value<'ctx>, CodegenError> {
    if arg.ty.is_static_array() {
        return array_arg_pointer(cg, arg);
    }
    let v = cg.lower_expr(arg)?;
    let reading = Signedness::from_signed(arg.ty.scalar_signedness().is_signed());
    announce_arg_range(
        cg,
        ArgValue {
            value: v,
            range,
            reading,
        },
    )?;
    // Nothing is adapted here: an enum argument carries its own layout, and a
    // `T | null` argument arrives in the target shape, sema having wrapped a
    // widening one in a `NullableWrap` cast.
    Ok(v)
}

/// A lowered argument, what was proved about it, and the signedness its type
/// reads its bits with.
struct ArgValue<'ctx> {
    value: Value<'ctx>,
    range: ProvenRange,
    reading: Signedness,
}

/// Announces this argument's proven bound to the optimiser: `assume(arg >= floor)`
/// right before the call, and `assume(arg <= ceiling)` when the range carries a
/// ceiling. After LLVM inlines an accessor like `ArrayList.get`, these facts
/// dominate its `index < 0` guard and, when the ceiling is tight enough, its
/// upper-bounds guard, so the guards fold away.
///
/// A no-op for an unproven argument, a bound sema judged inert, or a non-integer
/// value: `ProvenRange::to_announce` answers both what was proved and whether
/// announcing it buys anything.
///
/// `reading` is the argument type's own signedness: the bounds are mathematical
/// integers and the compare LLVM sees is a bit pattern at that signedness. The
/// kernel door `FnBuilder::assume_int_in_range` holds the width check, so a bound
/// the type cannot hold in `reading` is a broken stamp and an internal error.
fn announce_arg_range<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: ArgValue<'ctx>,
) -> Result<(), CodegenError> {
    let ArgValue {
        value: v,
        range,
        reading,
    } = arg;
    let Some(announced) = range.to_announce() else {
        return Ok(());
    };
    // The door refuses a non-integer as a shape error; here it is a withhold.
    if v.as_int().is_none() {
        return Ok(());
    }
    let assume_fn = assume::intr_assume(cg.context, &cg.mcg.module)?;
    cg.ir().assume_int_in_range(
        assume_fn,
        v,
        IntBounds::new(announced.floor, announced.ceiling)?,
        reading,
        &RangeAssumeLabels {
            lower: labels::LL_IDX_NONNEG,
            upper: labels::LL_IDX_UPPER_BOUND,
        },
    )?;
    Ok(())
}

/// The backing-storage pointer of a statically-sized array argument. A variant
/// unpacker on the addressing path: `Local` / `Param` resolve their slot address
/// directly, any other shape is lowered and spilled to an entry alloca so the
/// callee receives a pointer either way.
fn array_arg_pointer<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    match &arg.kind {
        HirExprKind::Local(id) => {
            let s = cg.resolve_local(*id, ctx_hint::ADDR_OF)?;
            match s {
                // The alloca of a local array IS its backing storage (contrast
                // the `Param::Alloca` arm, which must *load* a pointer).
                slot::LocalSlot::Alloca(a) => Ok(a.ptr().into()),
                slot::LocalSlot::Direct(v) => Ok(v),
            }
        }
        HirExprKind::Param(id) => {
            let s = cg.resolve_param(*id, ctx_hint::ADDR_OF)?;
            match s {
                slot::ParamSlot::Direct(v) => Ok(v),
                // The alloca of a spilled array *parameter* holds the pointer, not
                // the array; handing it on as the local arm does would give the
                // callee a pointer-to-pointer.
                slot::ParamSlot::Alloca(a) => {
                    let ptr_ty = cg.pointer_type();
                    Ok(cg
                        .ir()
                        .load(ptr_ty, a.ptr(), labels::LL_ARRAY_ARG_PTR_LOAD)?
                        .into())
                }
            }
        }
        // Every occurrence is lowered and spilled for itself. A node id is
        // not an identity to memoise on: synthesised nodes share one, and an
        // occurrence skipped for another's spill would hand the callee that
        // other argument, or drop an evaluation the program wrote.
        _ => {
            let v = cg.lower_expr(arg)?;
            let ty = v.repr();
            let ptr = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?.ptr();
            Ok(ptr.into())
        }
    }
}

#[cfg(test)]
#[path = "args_tests.rs"]
mod tests;
