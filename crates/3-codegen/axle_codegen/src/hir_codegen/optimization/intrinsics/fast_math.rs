//! Fast-math flags driven by `HirFunction.fp_mode`.
//!
//! Maps an Axle [`FpMode`] to LLVM's `FastMathFlags` bit set, then
//! stamps the bundle on every float-emitting `build_float_*`
//! instruction site.
//!
//! The `FMF_*` constants below mirror LLVM's `FastMathFlags.h`
//! bit layout (see https://llvm.org/doxygen/FMF_8h_source.html);
//! they're kept as raw `u32` so the `flags_for` table reads as a
//! single bitwise OR. At the use site we wrap the result in
//! [`inkwell::values::FastMathFlags::from_bits_truncate`] — the
//! type is `#[repr(transparent)] u32` so the wrap is a no-op cast.
//! `set_fast_math_flags` returns `Result<(), InstructionValueError>`
//! whose Err arm is unreachable here because every call site gates
//! on `can_use_fast_math_flags()`.
//!
//! [`FpMode`]: axle_hir::FpMode

use axle_codegen_kernel::instruction_of;
use axle_hir::FpMode;
use inkwell::values::BasicValueEnum;
use inkwell::values::FastMathFlags;
use inkwell::values::{FloatValue, InstructionValue};

// LLVM `FastMathFlags` bit positions (`include/llvm/IR/FMF.h`):
//   Bit 0  AllowReassoc
//   Bit 1  NoNaNs
//   Bit 2  NoInfs
//   Bit 3  NoSignedZeros
//   Bit 4  AllowReciprocal
//   Bit 5  AllowContract
//   Bit 6  ApproxFunc
const FMF_ALLOW_REASSOC: u32 = 1 << 0;
const FMF_NO_NANS: u32 = 1 << 1;
const FMF_NO_INFS: u32 = 1 << 2;
const FMF_NO_SIGNED_ZEROS: u32 = 1 << 3;
const FMF_ALLOW_RECIPROCAL: u32 = 1 << 4;
const FMF_ALLOW_CONTRACT: u32 = 1 << 5;
const FMF_APPROX_FUNC: u32 = 1 << 6;

const FMF_FAST_ALL: u32 = FMF_ALLOW_REASSOC
    | FMF_NO_NANS
    | FMF_NO_INFS
    | FMF_NO_SIGNED_ZEROS
    | FMF_ALLOW_RECIPROCAL
    | FMF_ALLOW_CONTRACT
    | FMF_APPROX_FUNC;

/// Map an [`FpMode`] to the LLVM fast-math flag bundle.
pub(in crate::hir_codegen) fn flags_for(mode: FpMode) -> u32 {
    match mode {
        FpMode::Strict => 0,
        FpMode::Contract => FMF_ALLOW_CONTRACT,
        FpMode::Fast => FMF_FAST_ALL,
    }
}

/// Stamp the fast-math flag bundle for `mode` onto `value`'s
/// underlying instruction. Silently no-ops when the value isn't a
/// genuine LLVM instruction (constants don't accept fast-math
/// flags) — same conservative shape as `loops::metadata`.
pub(in crate::hir_codegen) fn apply_to_float(value: FloatValue<'_>, mode: FpMode) {
    let flags = flags_for(mode);
    if flags == 0 {
        return;
    }
    if let Some(inst) = value.as_instruction() {
        if inst.can_use_fast_math_flags() {
            // `FastMathFlags` is a `#[repr(transparent)] u32` over the LLVM
            // bitset, so `from_bits_truncate` is a no-op cast that keeps the
            // `FMF_*` constants reusable.
            //
            // The refusal is discarded because the guard above is what it
            // reports: inkwell rejects the flags exactly when the opcode does
            // not accept them, which `can_use_fast_math_flags` has already
            // ruled out. Were that to change, the direction is safe — an
            // unstamped flag bundle costs the optimisation and cannot make
            // the program compute anything else.
            let _ = inst.set_fast_math_flags(FastMathFlags::from_bits_truncate(flags));
        }
    }
}

/// Stamp directly on an [`InstructionValue`] when the caller
/// already holds one (e.g. `build_float_compare` returns an
/// `IntValue` whose owning instruction is the fcmp).
pub(in crate::hir_codegen) fn apply_to_instruction(inst: InstructionValue<'_>, mode: FpMode) {
    let flags = flags_for(mode);
    if flags == 0 {
        return;
    }
    if inst.can_use_fast_math_flags() {
        // See `apply_to_float` for the cast and for why the refusal is
        // discarded: the guard above is the condition it reports.
        let _ = inst.set_fast_math_flags(FastMathFlags::from_bits_truncate(flags));
    }
}

/// Stamp the fast-math bundle on the instruction backing an FP-producing
/// **result** value — a float scalar (reduce / `sqrt` / …), a SIMD
/// vector (lane-wise arith / `fma`), or the `i1`/vector-of-`i1` a float
/// compare yields. Reaches the concrete value's instruction without a
/// panicking `into_*_value()` downcast, and relies on
/// `can_use_fast_math_flags` to no-op on any instruction (e.g. an
/// integer op) that doesn't accept FMF. The uniform entry point for the
/// vector-builtin call sites whose result type varies.
pub(in crate::hir_codegen) fn apply_to_value(value: BasicValueEnum<'_>, mode: FpMode) {
    if let Some(inst) = instruction_of(value) {
        apply_to_instruction(inst, mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    /// Build `fadd double %a, %b` and stamp `mode`'s flags on it, then
    /// return the printed IR. Exercises the real
    /// `FastMathFlags::from_bits_truncate` path so the inkwell↔LLVM bit
    /// mapping is observed end-to-end, not just the local `flags_for`
    /// table.
    fn fadd_ir_with_mode(mode: FpMode) -> String {
        let context = Context::create();
        let module = context.create_module("fmf_ir_test");
        let builder = context.create_builder();
        let f64_ty = context.f64_type();
        let fn_ty = f64_ty.fn_type(&[f64_ty.into(), f64_ty.into()], false);
        let f = module.add_function("fadd_probe", fn_ty, None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let a = f.get_nth_param(0).expect("param 0").into_float_value();
        let b = f.get_nth_param(1).expect("param 1").into_float_value();
        let sum = builder.build_float_add(a, b, "sum").expect("fadd");
        apply_to_float(sum, mode);
        builder.build_return(Some(&sum)).expect("ret");
        module.print_to_string().to_string()
    }

    /// Pins the inkwell 0.9 → LLVM-18 `FastMathFlags` bit correspondence:
    /// `FpMode::Fast` (every bit set) must print the `fast` shorthand on
    /// the `fadd`. If an inkwell bump reorders/remaps the bits, this
    /// fails loudly instead of silently emitting the wrong flags.
    #[test]
    fn fast_mode_emits_fast_flag_in_ir() {
        let ir = fadd_ir_with_mode(FpMode::Fast);
        assert!(
            ir.contains("fadd fast"),
            "FpMode::Fast must print `fadd fast`; got:\n{ir}"
        );
    }

    /// `FpMode::Contract` sets only the contract bit — LLVM prints the
    /// `contract` flag (not the `fast` shorthand), pinning that a single
    /// bit maps to the intended flag.
    #[test]
    fn contract_mode_emits_contract_flag_in_ir() {
        let ir = fadd_ir_with_mode(FpMode::Contract);
        assert!(
            ir.contains("contract"),
            "FpMode::Contract must print the `contract` flag; got:\n{ir}"
        );
        assert!(
            !ir.contains("fadd fast"),
            "FpMode::Contract must NOT print the `fast` shorthand; got:\n{ir}"
        );
    }

    #[test]
    fn strict_emits_no_flags() {
        assert_eq!(flags_for(FpMode::Strict), 0);
    }

    #[test]
    fn contract_emits_only_contract_bit() {
        assert_eq!(flags_for(FpMode::Contract), FMF_ALLOW_CONTRACT);
    }

    #[test]
    fn fast_emits_every_bit() {
        let f = flags_for(FpMode::Fast);
        assert_eq!(f & FMF_ALLOW_REASSOC, FMF_ALLOW_REASSOC);
        assert_eq!(f & FMF_NO_NANS, FMF_NO_NANS);
        assert_eq!(f & FMF_NO_INFS, FMF_NO_INFS);
        assert_eq!(f & FMF_NO_SIGNED_ZEROS, FMF_NO_SIGNED_ZEROS);
        assert_eq!(f & FMF_ALLOW_RECIPROCAL, FMF_ALLOW_RECIPROCAL);
        assert_eq!(f & FMF_ALLOW_CONTRACT, FMF_ALLOW_CONTRACT);
        assert_eq!(f & FMF_APPROX_FUNC, FMF_APPROX_FUNC);
    }
}
