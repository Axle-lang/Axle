//! Direct-`@llvm` lowering for faithful libm `extern "C" fn` bindings.
//!
//! Sema's `hir_analyses::intrinsic_lowering` stamps
//! [`axle_hir_core::tables::intrinsics::IntrinsicLowering`] on an `extern "C" fn` whose
//! `@link(symbol = …)` is a 1:1 IEEE operation (`sqrt` / `fabs` / `floor` /
//! `ceil` / `trunc`, plus the `f32` `floor` / `ceil`). When the call lowerer
//! resolves such a callee it routes here instead of emitting `call @<sym>`
//! into libm: this emits `@llvm.<op>.f64` (`.f32` for the single-precision
//! pair) on the single argument, which LLVM folds to one native instruction
//! (`sqrtsd`, `andpd` for `fabs`, the SSE4.1 rounders for `floor` / `ceil` /
//! `trunc`).
//!
//! Codegen reads the stamped fact off the callee — it never inspects
//! the symbol name to pick the intrinsic.

use axle_hir_core::tables::intrinsics::IntrinsicLowering;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::FloatBits;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::fast_math;
use crate::ProgramCodegen;

/// The `llvm.<stem>.f<width>` intrinsic a stamped [`IntrinsicLowering`] stands
/// for: its stem and the float width it computes in.
struct IntrinsicShape {
    stem: &'static str,
    width: FloatBits,
}

/// Single source of truth for the `IntrinsicLowering` → LLVM intrinsic
/// mapping on the codegen side.
fn intrinsic_shape(kind: IntrinsicLowering) -> IntrinsicShape {
    let (stem, width) = match kind {
        IntrinsicLowering::Sqrt => ("sqrt", FloatBits::B64),
        IntrinsicLowering::Fabs => ("fabs", FloatBits::B64),
        IntrinsicLowering::Floor => ("floor", FloatBits::B64),
        IntrinsicLowering::Ceil => ("ceil", FloatBits::B64),
        IntrinsicLowering::Trunc => ("trunc", FloatBits::B64),
        IntrinsicLowering::FloorF32 => ("floor", FloatBits::B32),
        IntrinsicLowering::CeilF32 => ("ceil", FloatBits::B32),
    };
    IntrinsicShape { stem, width }
}

/// Emit `@llvm.<op>.f<width>(arg)` for a faithful-libm intrinsic call.
///
/// `args` must hold exactly the one operand, of the width the libm binding
/// declares; sema typed and arity-checked the call, so a mismatch
/// here is a sema↔codegen drift surfaced as a typed internal error,
/// never a silent coercion.
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: IntrinsicLowering,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let shape = intrinsic_shape(kind);
    let symbol = labels::ll_float_unary_intrinsic(shape.stem, shape.width);
    if args.len() != 1 {
        return Err(internal_err(msg::float_intrinsic_arity(
            &symbol,
            args.len(),
        )));
    }
    let arg = cg.lower_expr(&args[0])?;
    let float_ty = cg.types().float(shape.width);
    let lowered = downcast::expect_float(arg, "faithful-libm intrinsic argument is a float")?;
    if lowered.repr() != float_ty {
        return Err(internal_err(msg::float_intrinsic_operand_width_mismatch(
            &symbol,
            shape.width,
        )));
    }
    let call_args = CallArgs::new().and(lowered);
    let signature = call_args.fn_type(float_ty)?;
    let func = cg.declare_shaped_fn(&symbol, signature)?;
    let site = cg.ir().call(func, &call_args, labels::LL_NOOP)?;
    let basic = cg.call_basic_value(site, msg::float_intrinsic_no_value(&symbol))?;
    // `sqrt` under `@float(fast)` gains `afn`/`nnan`/`ninf` (domain-check-free
    // approximation); the exact libm intrinsics take no useful flag, and
    // `apply_to_value` no-ops when the flag bundle is empty (`Contract`).
    fast_math::apply_to_value(basic, cg.current_fp_mode());
    Ok(basic)
}
