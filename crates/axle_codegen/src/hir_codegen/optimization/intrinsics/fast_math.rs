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

use axle_hir::FpMode;
use inkwell::values::{BasicValueEnum, FloatValue, InstructionValue};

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
            // inkwell 0.9 wraps the LLVM `unsigned` bitset in a typed
            // `FastMathFlags` newtype. The underlying bit values are
            // identical (the type is `#[repr(transparent)] u32`), so
            // `from_bits_truncate` is a no-op cast that keeps the
            // existing `FMF_*` constants reusable.
            let _ =
                inst.set_fast_math_flags(inkwell::values::FastMathFlags::from_bits_truncate(flags));
        }
    }
}

/// Same as [`apply_to_float`] but accepts a [`BasicValueEnum`] —
/// callers that pass a generic value (post-coerce float ops) can
/// use this without the explicit float-type narrowing.
#[allow(dead_code)]
pub(in crate::hir_codegen) fn apply_to_basic(value: BasicValueEnum<'_>, mode: FpMode) {
    if let BasicValueEnum::FloatValue(fv) = value {
        apply_to_float(fv, mode);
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
        let _ = inst.set_fast_math_flags(inkwell::values::FastMathFlags::from_bits_truncate(flags));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
