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
    let mut out = CallArgs::with_capacity(args.len());
    push_lowered_args(cg, &mut out, ArgList { args, proofs })?;
    Ok(out)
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
    let mut out = CallArgs::with_capacity(args.len() + 1);
    out.push(first);
    push_lowered_args(cg, &mut out, ArgList { args, proofs })?;
    Ok(out)
}

/// The arguments of one call site and what was proved about them.
struct ArgList<'a> {
    args: &'a [HirExpr],
    proofs: ArgProofs<'a>,
}

/// Lowers each argument and appends it to `out`: the one owner of the
/// per-argument convention, shared by both entry points.
fn push_lowered_args<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    out: &mut CallArgs<'ctx>,
    list: ArgList<'_>,
) -> Result<(), CodegenError> {
    for (i, a) in list.args.iter().enumerate() {
        out.push(lower_arg(cg, a, list.proofs.at(i))?);
    }
    Ok(())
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
mod tests {
    use axle_common::IntBits;
    use axle_diagnostics::Span;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{
        ArraySize, HirNodeId, HirProgram, HirType, Interval, LocalId, ParamId, POS_INF,
    };

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::{Addr, Context};
    use axle_codegen_kernel::types::array_type_of;
    use axle_codegen_kernel::widths::SignFill;

    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};

    /// Build a bare `ProgramCodegen` with the builder positioned in a fresh
    /// `void()` function entry block, ready to emit an assume — mirrors
    /// `optimization::intrinsics::assume`'s own test harness.
    fn cg_with_entry<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "args_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let f = cg.mcg.module.declare_function(
            "probe",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let entry = cg.ir().append_in(f, "entry");
        cg.ir().position(entry);
        cg
    }

    /// A non-constant `i32` SSA value (an alloca + load), so the bound's
    /// compare never folds to a constant the door would skip (`true`) or
    /// refuse (`false`).
    fn dynamic_i32<'ctx>(cg: &mut ProgramCodegen<'ctx, '_>) -> Value<'ctx> {
        let i32_ty = cg.types().int(IntBits::B32);
        let slot = cg.ir().alloca_in_entry(i32_ty, "x").expect("alloca");
        cg.ir().load(i32_ty, slot, "v").expect("load").into()
    }

    /// A `CallEffect` whose single argument carries `range`.
    fn effect_with(range: ProvenRange) -> CallEffect {
        let mut e = CallEffect::default();
        e.site_mut().arg_ranges = vec![range];
        e
    }

    #[test]
    fn test_announce_arg_range_finite_bound_emits_sign_and_upper_bound_assumes() {
        // A masked-index proof ([0, 1023]) must reach codegen as BOTH
        // bounds, not just the sign.
        let hir = HirProgram::default();
        let context = Context::new();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let effect = effect_with(ProvenRange::Proven(Interval::range(0, 1023)));
        announce_arg_range(
            &mut cg,
            ArgValue {
                value: v,
                range: ArgProofs::Stamped(&effect).at(0),
                reading: Signedness::Signed,
            },
        )
        .expect("announce_arg_range must succeed");
        let ir = cg.mcg.module.ir_text();
        assert_eq!(
            ir.matches("call void @llvm.assume").count(),
            2,
            "a finite [lo, hi] must emit both the sign and upper-bound assumes:\n{ir}"
        );
        assert!(
            ir.contains("idx.upper_bound"),
            "the upper-bound compare must use the dedicated label:\n{ir}"
        );
        assert!(
            ir.contains("1023"),
            "the upper bound constant must appear in the IR:\n{ir}"
        );
    }

    #[test]
    fn test_announce_arg_range_unbounded_hi_emits_only_sign_assume() {
        // A widened, never-masked value stays `[0, +inf)`: proven
        // non-negative, but with no finite upper bound to assume.
        let hir = HirProgram::default();
        let context = Context::new();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let effect = effect_with(ProvenRange::Proven(Interval::range(0, POS_INF)));
        announce_arg_range(
            &mut cg,
            ArgValue {
                value: v,
                range: ArgProofs::Stamped(&effect).at(0),
                reading: Signedness::Signed,
            },
        )
        .expect("announce_arg_range must succeed");
        let ir = cg.mcg.module.ir_text();
        assert_eq!(
            ir.matches("call void @llvm.assume").count(),
            1,
            "an unbounded hi must emit only the sign assume:\n{ir}"
        );
        assert!(
            !ir.contains("idx.upper_bound"),
            "no upper-bound compare when hi is unbounded ([`POS_INF`]):\n{ir}"
        );
    }

    #[test]
    fn test_announce_arg_range_unproven_arg_emits_nothing() {
        // Nothing was proved about this argument, so nothing sound can be
        // assumed — which is also what a site with no carrier answers.
        let hir = HirProgram::default();
        let context = Context::new();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let arg = ArgValue {
            value: v,
            range: ArgProofs::NoCarrier.at(0),
            reading: Signedness::Signed,
        };
        announce_arg_range(&mut cg, arg).expect("announce_arg_range must succeed");
        let ir = cg.mcg.module.ir_text();
        assert!(
            !ir.contains("@llvm.assume"),
            "an unproven argument must emit no assume:\n{ir}"
        );
    }

    #[test]
    fn test_announce_arg_range_inert_bound_emits_nothing() {
        // The state a proven/suppressed pair of sets could not express: the
        // bound holds, and announcing it would only cost instructions.
        let hir = HirProgram::default();
        let context = Context::new();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let effect = effect_with(ProvenRange::ProvenButInert(Interval::range(0, 1023)));
        announce_arg_range(
            &mut cg,
            ArgValue {
                value: v,
                range: ArgProofs::Stamped(&effect).at(0),
                reading: Signedness::Signed,
            },
        )
        .expect("announce_arg_range must succeed");
        let ir = cg.mcg.module.ir_text();
        assert!(
            !ir.contains("@llvm.assume"),
            "an inert bound must emit no assume:\n{ir}"
        );
    }

    #[test]
    fn test_announce_arg_range_past_the_stamped_list_emits_nothing() {
        // An argument list longer than the stamped ranges must answer
        // "nothing proved" rather than borrow a neighbour's bound.
        let hir = HirProgram::default();
        let context = Context::new();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let effect = effect_with(ProvenRange::Proven(Interval::range(0, 1023)));
        announce_arg_range(
            &mut cg,
            ArgValue {
                value: v,
                range: ArgProofs::Stamped(&effect).at(1),
                reading: Signedness::Signed,
            },
        )
        .expect("announce_arg_range must succeed");
        let ir = cg.mcg.module.ir_text();
        assert!(
            !ir.contains("@llvm.assume"),
            "an out-of-range index must emit no assume:\n{ir}"
        );
    }

    fn array_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        }
    }

    /// A `Local` array argument's own alloca IS its backing storage —
    /// `array_arg_pointer` must pass that pointer straight through with
    /// no extra spill alloca.
    #[test]
    fn test_array_arg_pointer_local_slot_passes_alloca_address_directly() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let arr_ty = array_type_of(cg.types().int(IntBits::B32), 4).expect("four i32s fit LLVM");
        let alloca = cg.ir().alloca_in_entry(arr_ty, "arr").expect("alloca");
        cg.state
            .bindings
            .locals
            .insert(0, slot::LocalSlot::Alloca(Addr::assume(alloca, arr_ty)));

        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            array_ty(),
            HirExprKind::Local(LocalId::new(0)),
        );
        let result = array_arg_pointer(&mut cg, &arg).expect("array_arg_pointer must succeed");
        assert_eq!(
            result.as_pointer(),
            Some(alloca),
            "a Local array's own alloca must be returned verbatim"
        );
        let ir = cg.mcg.module.ir_text();
        assert_eq!(
            ir.matches(" alloca ").count(),
            1,
            "no extra spill alloca for a Local array arg:\n{ir}"
        );
    }

    /// A spilled array `Param` (`ParamSlot::Alloca`) holds a POINTER at
    /// its alloca, not the array itself — `array_arg_pointer` must load
    /// through it once rather than handing the callee a
    /// pointer-to-pointer.
    #[test]
    fn test_array_arg_pointer_param_slot_loads_indirect_pointer() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let ptr_ty = cg.pointer_type();
        let slot_alloca = cg
            .ir()
            .alloca_in_entry(ptr_ty, "arr_param_slot")
            .expect("alloca");
        cg.state.bindings.params.insert(
            0,
            slot::ParamSlot::Alloca(Addr::assume(slot_alloca, ptr_ty)),
        );

        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            array_ty(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let result = array_arg_pointer(&mut cg, &arg).expect("array_arg_pointer must succeed");
        assert!(result.as_pointer().is_some());
        let ir = cg.mcg.module.ir_text();
        assert!(
            ir.contains(&format!(
                "{} = load ptr, ptr",
                labels::LL_ARRAY_ARG_PTR_LOAD
            )),
            "a spilled array PARAM must be indirected through one load:\n{ir}"
        );
    }

    /// Two different computed arguments that carry one node id — the id every
    /// synthesised node shares — each get their own spill holding their own
    /// value. Memoising the spill on the id hands the second call the first
    /// argument's storage.
    #[test]
    fn test_array_arg_pointer_spills_each_computed_argument_for_itself() {
        const SHARED_NODE_ID: u32 = 0;
        const FIRST_VALUE: i128 = 42;
        const SECOND_VALUE: i128 = 77;

        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let computed = |value: i128| {
            HirExpr::new(
                HirNodeId::new(SHARED_NODE_ID),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(value),
            )
        };

        let first = array_arg_pointer(&mut cg, &computed(FIRST_VALUE)).expect("the first spills");
        let second =
            array_arg_pointer(&mut cg, &computed(SECOND_VALUE)).expect("the second spills");

        assert_ne!(
            first, second,
            "two arguments must not share one spill because they share a node id"
        );
        let ir = cg.mcg.module.ir_text();
        assert!(
            ir.contains(&format!("store i32 {SECOND_VALUE}")),
            "the second argument's own value must reach its spill:\n{ir}"
        );
    }

    /// `lower_args_prepended` must place the already-lowered receiver
    /// at slot 0, followed by the lowered user arguments in source
    /// order — the convention every method-call emission site relies on.
    #[test]
    fn test_lower_args_prepended_places_receiver_first_then_args_in_order() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let i32_ty = cg.types().int(IntBits::B32);
        let receiver = Value::from(i32_ty.const_bits(11, SignFill::Zeroed));
        let args = vec![
            HirExpr::new(
                HirNodeId::new(1),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(22),
            ),
            HirExpr::new(
                HirNodeId::new(2),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(33),
            ),
        ];
        let out = lower_args_prepended(&mut cg, receiver, &args, ArgProofs::NoCarrier)
            .expect("lower_args_prepended must succeed");
        assert_eq!(
            out.len(),
            3,
            "receiver + 2 args must yield 3 metadata slots"
        );
        assert_eq!(out.const_int_at(0), Some(11), "slot 0 must be the receiver");
        assert_eq!(
            out.const_int_at(1),
            Some(22),
            "slot 1 must be the first arg"
        );
        assert_eq!(
            out.const_int_at(2),
            Some(33),
            "slot 2 must be the second arg"
        );
    }
}
