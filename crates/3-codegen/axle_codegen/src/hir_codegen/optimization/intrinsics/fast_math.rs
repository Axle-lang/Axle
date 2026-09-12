//! Which fast-math bundle a function's [`FpMode`] asks for.
//!
//! The policy only. LLVM's bit layout, the opcode guard and the stamping live
//! in the kernel ([`axle_codegen_kernel::fp::FastMath`]); what this module holds is
//! the one thing that names an Axle concept — the mapping from the mode sema
//! stamped on the function to the flags that mode has earned.
//!
//! [`FpMode`]: axle_hir::FpMode

use axle_hir::FpMode;

use axle_codegen_kernel::fp;
use axle_codegen_kernel::fp::FastMath;
use axle_codegen_kernel::ir::{Float, Instruction, Value};

/// The bundle `mode` earns.
///
/// `Strict` claims nothing. `Contract` claims only that a multiply and an add
/// may fuse, which changes rounding and nothing else. `Fast` claims every
/// flag, including that no operand is a NaN or an infinity — an assumption
/// LLVM will fold on, so it is a claim about the program rather than a
/// preference about the output.
pub(in crate::hir_codegen) fn flags_for(mode: FpMode) -> FastMath {
    match mode {
        FpMode::Strict => FastMath::NONE,
        FpMode::Contract => FastMath::ALLOW_CONTRACT,
        FpMode::Fast => FastMath::ALL,
    }
}

/// Stamp `mode`'s bundle on the instruction backing a float value.
pub(in crate::hir_codegen) fn apply_to_float(value: Float<'_>, mode: FpMode) {
    if let Some(inst) = value.instruction() {
        fp::stamp_fast_math(inst, flags_for(mode));
    }
}

/// Stamp directly, when the caller already holds the instruction — a float
/// compare returns an `IntValue` whose owning instruction is the `fcmp`.
pub(in crate::hir_codegen) fn apply_to_instruction(inst: Instruction<'_>, mode: FpMode) {
    fp::stamp_fast_math(inst, flags_for(mode));
}

/// Stamp on an FP-producing **result** whose type varies — a float scalar, a
/// SIMD vector, or the `i1` a float compare yields. The uniform entry point
/// for the vector-builtin sites.
pub(in crate::hir_codegen) fn apply_to_value(value: Value<'_>, mode: FpMode) {
    fp::stamp_fast_math_on_value(value, flags_for(mode));
}

#[cfg(test)]
mod tests {
    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::types::FloatBits;

    use super::*;

    /// Build `fadd double %a, %b`, stamp `mode`, and return the printed IR.
    ///
    /// Asserted on the IR rather than on `flags_for`'s value: the mapping from
    /// a bundle to what LLVM prints crosses inkwell's `#[repr(transparent)]`
    /// cast, and a bit reordered by a dependency bump would leave `flags_for`
    /// correct and the emitted flags wrong.
    fn fadd_ir_with_mode(mode: FpMode) -> String {
        let context = Context::new();
        let module = context.open_module("fmf_ir_test");
        let builder = context.open_builder();
        let f64_ty = context.types().float(FloatBits::B64);
        let fn_ty = FnParams::new().and(f64_ty).and(f64_ty).fn_type(f64_ty);
        let f = module.declare_function("fadd_probe", fn_ty, None);
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        let a = f.param(0).and_then(Value::as_float).expect("param 0");
        let b = f.param(1).and_then(Value::as_float).expect("param 1");
        let sum = builder.ir().float_add(a, b, "sum").expect("fadd");
        apply_to_float(sum, mode);
        builder.ir().ret(Some(sum.into())).expect("ret");
        module.ir_text()
    }

    #[test]
    fn fast_mode_emits_fast_flag_in_ir() {
        let ir = fadd_ir_with_mode(FpMode::Fast);
        assert!(
            ir.contains("fadd fast"),
            "FpMode::Fast must print `fadd fast`; got:\n{ir}"
        );
    }

    /// A single bit maps to the flag it names: `contract` prints, and the
    /// `fast` shorthand does not.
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
        let ir = fadd_ir_with_mode(FpMode::Strict);
        assert!(
            ir.contains("fadd double") && !ir.contains("contract") && !ir.contains("fadd fast"),
            "FpMode::Strict must print a bare `fadd`; got:\n{ir}"
        );
        assert_eq!(flags_for(FpMode::Strict), FastMath::NONE);
    }

    /// `Fast` is every flag, `Contract` exactly one of them — the two claims
    /// the mode table makes about the bundle it returns.
    #[test]
    fn each_mode_claims_what_it_names() {
        assert_eq!(flags_for(FpMode::Fast), FastMath::ALL);
        assert_eq!(flags_for(FpMode::Contract), FastMath::ALLOW_CONTRACT);
        assert_ne!(FastMath::ALL, FastMath::ALLOW_CONTRACT);
    }
}
