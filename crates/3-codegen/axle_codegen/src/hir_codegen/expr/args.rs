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
use axle_hir::{HirExpr, HirExprKind, Interval, POS_INF};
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
/// (`nonneg_values`), emit `assume(arg >= lo)` right before the call — and,
/// when the proven interval also carries a finite upper bound `hi` (rather
/// than [`POS_INF`]), a second `assume(arg <= hi)`. After LLVM inlines an
/// accessor like `ArrayList.get`, these facts dominate its `index < 0` guard
/// and (when `hi` is tight enough) its upper-bounds guard, so the guard(s) —
/// and the `T | null` they feed — fold away. A no-op for an unproven arg or a
/// non-integer value: codegen reads the stamped interval and re-derives
/// nothing (CONV-001).
fn assume_nonneg_if_stamped<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    arg: &HirExpr,
    v: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError> {
    // Sema proved the interval and then asked the second question: can the
    // callee act on it? A parameter it never compares, indexes or divides
    // with cannot be folded against, so the two `icmp`s and two
    // `llvm.assume`s would be four instructions per call with no consumer.
    // The set is the stamped answer (`hir_analyses::assume_utility`); codegen
    // reads it and re-derives nothing (CONV-001).
    if cg.hir.assume_suppressed.contains(&arg.id) {
        return Ok(());
    }
    let Some(interval) = cg.hir.nonneg_values.get(&arg.id).copied() else {
        return Ok(());
    };
    // ⊥ (unreachable code) proves nothing concrete about a runtime value —
    // there is nothing sound to assume, and the site is dead anyway.
    let Interval::Range { lo, hi } = interval else {
        return Ok(());
    };
    let BasicValueEnum::IntValue(iv) = v else {
        return Ok(());
    };
    let int_ty = iv.get_type();
    // `lo` is finite and non-negative here: every writer of `nonneg_values`
    // only records an interval that passed `Interval::is_nonneg` (`lo >= 0`).
    // Since the emitted `assume(iv >= lo)` is UB when violated, defend against
    // a future writer drifting: a negative `lo` would cast to a huge unsigned
    // const → `assume(false)` → silent path deletion. Drop the assume instead.
    if lo < 0 {
        return Ok(());
    }
    let lo_const = cg.ir().const_int_of(int_ty, lo as u64, false);
    let ge = cg
        .ir()
        .int_compare(IntPredicate::SGE, iv, lo_const, labels::LL_IDX_NONNEG)?;
    assume::emit_assume(cg, ge)?;
    if hi != POS_INF {
        let hi_const = cg.ir().const_int_of(int_ty, hi as u64, false);
        let le =
            cg.ir()
                .int_compare(IntPredicate::SLE, iv, hi_const, labels::LL_IDX_UPPER_BOUND)?;
        assume::emit_assume(cg, le)?;
    }
    Ok(())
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
            // A computed (non-lvalue) array temp. If this exact
            // argument node is lowered again in the same block — a
            // transform pass can clone a subtree without minting fresh
            // `HirNodeId`s (`auto_vectorize`'s documented duplication
            // contract is the one place this already happens) — the
            // cached alloca is reused instead of spilling a second time.
            // Sound regardless of why the repeat happened: the alloca
            // lives in the entry block (dominates every block in the
            // function) and nothing else ever writes through it, so the
            // cached pointer's content stays exactly what this node
            // evaluates to for as long as the entry survives.
            if let Some(ptr) = cg.cached_array_arg_spill(arg.id) {
                return Ok(ptr.into());
            }
            let v = cg.lower_expr(arg)?;
            let ty = v.get_type();
            let ptr = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?;
            cg.record_array_arg_spill(arg.id, ptr);
            Ok(ptr.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};
    use axle_diagnostics::Span;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::{ArraySize, HirNodeId, HirProgram, HirType, LocalId, ParamId};
    use inkwell::context::Context;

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
        let void_ty = context.void_type();
        let f = cg
            .mcg
            .module
            .add_function("probe", void_ty.fn_type(&[], false), None);
        let entry = context.append_basic_block(f, "entry");
        cg.ir().position(entry);
        cg
    }

    /// A non-constant `i32` SSA value (an alloca + load), so
    /// `emit_assume`'s literal-true fast path never masks the assertions
    /// below.
    fn dynamic_i32<'ctx>(cg: &mut ProgramCodegen<'ctx, '_>) -> BasicValueEnum<'ctx> {
        let i32_ty = cg.context.i32_type();
        let slot = cg.ir().alloca_in_entry(i32_ty, "x").expect("alloca");
        cg.ir().load(i32_ty, slot, "v").expect("load")
    }

    fn arg_expr(id: HirNodeId) -> HirExpr {
        HirExpr::new(
            id,
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    #[test]
    fn test_assume_nonneg_if_stamped_finite_bound_emits_sign_and_upper_bound_assumes() {
        // A masked-index proof ([0, 1023]) must reach codegen as BOTH
        // bounds, not just the sign.
        let id = HirNodeId::new(0);
        let mut hir = HirProgram::default();
        hir.nonneg_values.insert(id, Interval::range(0, 1023));
        let context = Context::create();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let arg = arg_expr(id);
        assume_nonneg_if_stamped(&mut cg, &arg, v).expect("assume_nonneg_if_stamped must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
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
    fn test_assume_nonneg_if_stamped_unbounded_hi_emits_only_sign_assume() {
        // A widened, never-masked value stays `[0, +inf)`: proven
        // non-negative, but with no finite upper bound to assume.
        let id = HirNodeId::new(0);
        let mut hir = HirProgram::default();
        hir.nonneg_values.insert(id, Interval::range(0, POS_INF));
        let context = Context::create();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let arg = arg_expr(id);
        assume_nonneg_if_stamped(&mut cg, &arg, v).expect("assume_nonneg_if_stamped must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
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
    fn test_assume_nonneg_if_stamped_unproven_arg_emits_nothing() {
        // No entry in `nonneg_values` at all — the argument was never
        // proven non-negative, so nothing sound can be assumed.
        let id = HirNodeId::new(0);
        let hir = HirProgram::default();
        let context = Context::create();
        let mut cg = cg_with_entry(&context, &hir);
        let v = dynamic_i32(&mut cg);
        let arg = arg_expr(id);
        assume_nonneg_if_stamped(&mut cg, &arg, v).expect("assume_nonneg_if_stamped must succeed");
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            !ir.contains("@llvm.assume"),
            "an unproven argument must emit no assume:\n{ir}"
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
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let arr_ty = cg.context.i32_type().array_type(4);
        let alloca = cg.ir().alloca_in_entry(arr_ty, "arr").expect("alloca");
        cg.state
            .bindings
            .locals
            .insert(0, slot::LocalSlot::Alloca(alloca));

        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            array_ty(),
            HirExprKind::Local(LocalId::new(0)),
        );
        let result = array_arg_pointer(&mut cg, &arg).expect("array_arg_pointer must succeed");
        assert_eq!(
            result,
            BasicValueEnum::PointerValue(alloca),
            "a Local array's own alloca must be returned verbatim"
        );
        let ir = cg.mcg.module.print_to_string().to_string();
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
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let ptr_ty = cg.opaque_ptr_type();
        let slot_alloca = cg
            .ir()
            .alloca_in_entry(ptr_ty, "arr_param_slot")
            .expect("alloca");
        cg.state
            .bindings
            .params
            .insert(0, slot::ParamSlot::Alloca(slot_alloca));

        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            array_ty(),
            HirExprKind::Param(ParamId::new(0)),
        );
        let result = array_arg_pointer(&mut cg, &arg).expect("array_arg_pointer must succeed");
        assert!(matches!(result, BasicValueEnum::PointerValue(_)));
        let ir = cg.mcg.module.print_to_string().to_string();
        assert!(
            ir.contains(&format!(
                "{} = load ptr, ptr",
                labels::LL_ARRAY_ARG_PTR_LOAD
            )),
            "a spilled array PARAM must be indirected through one load:\n{ir}"
        );
    }

    /// A computed (non-`Local`/non-`Param`) array temp is spilled into a
    /// fresh entry alloca the first time it's addressed; a second
    /// `array_arg_pointer` call on the exact same node id must reuse
    /// that cached spill rather than allocate + store again.
    #[test]
    fn test_array_arg_pointer_computed_temp_spills_once_and_reuses_cache() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);

        let arg = HirExpr::new(
            HirNodeId::new(7),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let first = array_arg_pointer(&mut cg, &arg).expect("first spill must succeed");
        let second = array_arg_pointer(&mut cg, &arg).expect("second call must reuse the cache");
        assert_eq!(
            first, second,
            "a repeated call for the same node id must return the same cached pointer"
        );
        let ir = cg.mcg.module.print_to_string().to_string();
        assert_eq!(
            ir.matches(" alloca ").count(),
            1,
            "a repeated computed-arg node id must not re-spill:\n{ir}"
        );
    }

    /// `lower_args_prepended` must place the already-lowered receiver
    /// at slot 0, followed by the lowered user arguments in source
    /// order — the convention every method-call emission site relies on.
    #[test]
    fn test_lower_args_prepended_places_receiver_first_then_args_in_order() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = cg_with_entry(&context, &hir);
        let i32_ty = cg.context.i32_type();
        let receiver = BasicValueEnum::IntValue(i32_ty.const_int(11, false));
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
        let out = lower_args_prepended(&mut cg, receiver, &args)
            .expect("lower_args_prepended must succeed");
        assert_eq!(
            out.len(),
            3,
            "receiver + 2 args must yield 3 metadata slots"
        );
        let extract = |m: BasicMetadataValueEnum| match m {
            BasicMetadataValueEnum::IntValue(i) => i.get_zero_extended_constant(),
            _ => None,
        };
        assert_eq!(extract(out[0]), Some(11), "slot 0 must be the receiver");
        assert_eq!(extract(out[1]), Some(22), "slot 1 must be the first arg");
        assert_eq!(extract(out[2]), Some(33), "slot 2 must be the second arg");
    }
}
