//! Argument lowering.
//!
//! Several call-emission sites lower each HIR argument and collect the values
//! into the [`CallArgs`] a call is emitted from. These functions own that loop,
//! so the sites stay a single `args::lower_args(...)?` call and the
//! per-argument bounds sema proved are announced from one place.

use axle_hir_core::ids::ParamId;
use axle_hir_core::verdict::{ParamPassing, ProvenRange, ReadOnlyArgSource};

use axle_hir::expr::{CallEffect, HirExpr, HirExprKind};
use axle_hir::program::HirParameter;

use axle_codegen_llvm_kernel::bounds::{IntBounds, RangeAssumeLabels};
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::ctx::resolve::ctx_hint;
use crate::error::{internal_err, msg, CodegenError};
use crate::optimization::intrinsics::assume;
use crate::{labels, read, slot};

/// What an interval analysis proved about the arguments of one call site.
///
/// A `Call` node carries the proofs positionally on its [`CallEffect`], so they
/// travel with the node through inlining and monomorphisation. The other
/// argument-bearing sites (a constructor invocation, a `super(...)` chain) have
/// no carrier, a state distinct from "carrier present, nothing proved", so it is
/// its own variant rather than a synthesised empty effect.
#[derive(Clone, Copy)]
pub(crate) enum ArgProofs<'a> {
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

    /// Where the pointer the read-only parameter at `index` receives points.
    fn read_only_source(self, index: usize) -> ReadOnlyArgSource {
        match self {
            ArgProofs::Stamped(e) => e.read_only_arg_source(index),
            ArgProofs::NoCarrier => ReadOnlyArgSource::FreshCopy,
        }
    }
}

/// Lowers HIR argument expressions into the [`CallArgs`] a call is emitted from.
pub(crate) fn lower_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
) -> Result<CallArgs<'ctx>, CodegenError> {
    Ok(call_list(None, lower_arg_values(cg, args, proofs)?))
}

/// [`lower_args`] for a call whose callee's parameters are known, so each argument
/// crosses the way its own parameter was stamped to take it.
///
/// `params` is positional over the arguments, receiver included; an argument
/// with no parameter at its position (a variadic tail) is passed as a value.
pub(crate) fn lower_args_to<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
    params: &[HirParameter],
) -> Result<CallArgs<'ctx>, CodegenError> {
    Ok(call_list(
        None,
        lower_arg_values_to(cg, args, proofs, params)?,
    ))
}

/// [`lower_args`] with one already-lowered value first, typically a method
/// receiver supplied separately. It is not part of `args`, so the proof indices
/// still line up with the HIR list.
pub(crate) fn lower_args_prepended<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    first: Value<'ctx>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
) -> Result<CallArgs<'ctx>, CodegenError> {
    Ok(call_list(Some(first), lower_arg_values(cg, args, proofs)?))
}

/// The evaluated arguments of a call whose receiver does not exist yet, so the
/// caller can place the receiver with [`call_list`] after the
/// evaluation. An allocation evaluates its constructor's arguments before it
/// obtains the block, and an argument that raises then abandons nothing.
///
/// The one owner of the per-argument convention, shared by every entry point.
pub(crate) fn lower_arg_values<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    lower_arg_values_to(cg, args, proofs, &[])
}

/// [`lower_arg_values`] against the parameters of a known callee.
fn lower_arg_values_to<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    args: &[HirExpr],
    proofs: ArgProofs<'_>,
    params: &[HirParameter],
) -> Result<Vec<Value<'ctx>>, CodegenError> {
    let mut values = Vec::with_capacity(args.len());

    for (index, arg) in args.iter().enumerate() {
        let passing = params
            .get(index)
            .map_or(ParamPassing::ByValue, read::parameter::passing);
        let source = proofs.read_only_source(index);
        values.push(lower_arg_passed(
            cg,
            arg,
            proofs.at(index),
            passing,
            source,
        )?);
    }

    Ok(values)
}

/// Lowers one argument the way its parameter takes it.
fn lower_arg_passed<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
    range: ProvenRange,
    passing: ParamPassing,
    source: ReadOnlyArgSource,
) -> Result<Value<'ctx>, CodegenError> {
    match passing {
        // A by-address argument is the `&place` sema lent: an ordinary pointer.
        ParamPassing::ByValue | ParamPassing::ByAddress => lower_arg(cg, arg, range),
        ParamPassing::ByReadOnlyAddress => lower_read_only(cg, arg, source),
    }
}

/// The address a read-only parameter receives: the storage the caller's own
/// parameter was handed when sema stamped the call so, else a copy made here.
///
/// The stamp is positional and travels with its call through rewrites that may
/// replace an argument, so it is held against the argument in hand first: a
/// stamp that does not describe it is a copy, which is always correct.
fn lower_read_only<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
    stamped: ReadOnlyArgSource,
) -> Result<Value<'ctx>, CodegenError> {
    let source = match stamped {
        ReadOnlyArgSource::FreshCopy => ReadOnlyArgSource::FreshCopy,
        ReadOnlyArgSource::CallersIncomingCopy(named) => {
            let reads_the_named_parameter = read::place::param_read(arg) == Some(named);
            let takes_it_read_only = cg
                .current_fn()
                .is_some_and(|f| read::parameter::is_read_only_address(f, named));
            match reads_the_named_parameter && takes_it_read_only {
                true => stamped,
                false => ReadOnlyArgSource::FreshCopy,
            }
        }
    };

    match source {
        ReadOnlyArgSource::FreshCopy => lower_private_copy(cg, arg),
        ReadOnlyArgSource::CallersIncomingCopy(param) => incoming_storage(cg, param),
    }
}

/// The storage the enclosing function's read-only parameter `param` was handed.
///
/// A parameter the function does not take behind a read-only address is a stamp
/// that contradicts the signature, and is refused rather than read as storage.
fn incoming_storage<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    param: ParamId,
) -> Result<Value<'ctx>, CodegenError> {
    let read_only = cg
        .current_fn()
        .is_some_and(|f| read::parameter::is_read_only_address(f, param));
    if !read_only {
        return Err(internal_err(msg::FORWARDED_ARG_NOT_READ_ONLY_PARAM));
    }
    let storage = cg.resolve_param(param, ctx_hint::FORWARDED_READ_ONLY_ARG)?;
    Ok(storage.as_alloca()?.ptr().into())
}

/// The address of a copy of the argument, made for this call alone.
///
/// The argument is evaluated once, as a value, into a slot of the entry block:
/// the callee reads what the argument was at the call, and neither it nor a write
/// through another path to the original can reach the other.
fn lower_private_copy<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let value = cg.lower_expr(arg)?;
    let ty = value.repr();
    let copy = cg.entry_alloca_init(ty, value, labels::LL_READONLY_ARG_COPY)?;
    Ok(copy.ptr().into())
}

/// The call list made of `receiver` (when there is one) followed by `values`.
pub(crate) fn call_list<'ctx>(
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
/// [`crate::types::HirTypeMapper::param_abi_type`] for why).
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
