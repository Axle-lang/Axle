//! Direct-`@llvm` lowering for faithful libm `extern "C" fn` bindings.
//!
//! Sema's `hir_analyses::intrinsic_lowering` stamps
//! [`axle_hir::IntrinsicLowering`] on an `extern "C" fn` whose
//! `@link(symbol = …)` is a 1:1 IEEE operation (`sqrt` / `fabs` / `floor` /
//! `ceil` / `trunc`). When the call lowerer resolves such a callee it
//! routes here instead of emitting `call @<sym>` into libm: this
//! emits `@llvm.<op>.f64` on the single `f64` argument, which LLVM
//! folds to one native instruction (`sqrtsd`, `andpd` for `fabs`, the
//! SSE4.1 rounders for `floor` / `ceil` / `trunc`).
//!
//! Codegen reads the stamped fact off the callee — it never inspects
//! the symbol name to pick the intrinsic (CONV-001).

use axle_hir::{HirExpr, IntrinsicLowering};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::types::FloatBits;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::fast_math;
use crate::labels;

/// Intrinsic stem for the `llvm.<stem>.f64` symbol of `kind`.
/// Single source of truth for the `IntrinsicLowering` → LLVM stem
/// mapping on the codegen side.
fn intrinsic_stem(kind: IntrinsicLowering) -> &'static str {
    match kind {
        IntrinsicLowering::Sqrt => "sqrt",
        IntrinsicLowering::Fabs => "fabs",
        IntrinsicLowering::Floor => "floor",
        IntrinsicLowering::Ceil => "ceil",
        IntrinsicLowering::Trunc => "trunc",
    }
}

/// Emit `@llvm.<op>.f64(arg)` for a faithful-libm intrinsic call.
///
/// `args` must hold exactly the one `f64` operand the libm binding
/// declares; sema typed and arity-checked the call, so a mismatch
/// here is a sema↔codegen drift surfaced as a typed internal error,
/// never a silent coercion.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: IntrinsicLowering,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let symbol = labels::ll_float_unary_intrinsic(intrinsic_stem(kind));
    if args.len() != 1 {
        return Err(internal_err(msg::float_intrinsic_arity(
            &symbol,
            args.len(),
        )));
    }
    let arg = cg.lower_expr(&args[0])?;
    let f64_ty = cg.types().float(FloatBits::B64);
    let lowered = downcast::expect_float(arg, "faithful-libm intrinsic argument is a float")?;
    if lowered.repr() != f64_ty {
        return Err(internal_err(msg::float_intrinsic_operand_not_f64(&symbol)));
    }
    let call_args = CallArgs::new().and(lowered);
    let signature = call_args.fn_type(f64_ty)?;
    let func = cg.declare_shaped_fn(&symbol, signature)?;
    let site = cg.ir().call(func, &call_args, labels::LL_NOOP)?;
    let basic = cg.call_basic_value(site, msg::float_intrinsic_no_value(&symbol))?;
    // `sqrt` under `@float(fast)` gains `afn`/`nnan`/`ninf` (domain-check-free
    // approximation); the exact libm intrinsics take no useful flag, and
    // `apply_to_value` no-ops when the flag bundle is empty (`Contract`).
    fast_math::apply_to_value(basic, cg.state.bindings.current_fp_mode);
    Ok(basic)
}
