//! Integer addition carrying LLVM's no-wrap flags (`nsw` / `nuw`).
//!
//! inkwell exposes `build_int_nsw_add` and `build_int_nuw_add` as two
//! *separate* constructors, and there is no constructor for an `add` that
//! carries **both** flags — the shape `IndVarSimplify` / SCEV want on a
//! loop induction proven non-negative and below the type maximum. Reaching
//! that shape means building the `add` and then setting the flag bits
//! through `llvm-sys`, which is `unsafe`.
//!
//! Where that `unsafe` lives is the whole point of this module. A back-end
//! lowerer that patches the flag itself carries a raw `llvm-sys` import and
//! its own `// SAFETY:` note — one per site, each re-derived. Centralising
//! it here is the same encapsulation argument that justifies the
//! `getelementptr` family in `gep.rs`: one audited place, and the rest of
//! the back-end never writes `LLVMSetNUW` again.
//!
//! The flags themselves are a **claim by the caller**: a wrong flag does
//! not produce a wrong value, it produces `poison`, and branching on that
//! `poison` is immediate undefined behaviour. The kernel assembles what it
//! is told; the proof that the addition cannot wrap is the caller's.

// The crate is `deny(unsafe_code)`; this module is one of its audited
// exemptions (the crate root lists them and says why `deny` rather than
// `forbid`). It exists so the flag patch is written once here instead of at
// every back-end site that needs a both-flags `add`.
#![allow(unsafe_code)]

use inkwell::values::{AsValueRef, InstructionOpcode, IntValue};

use super::{FnBuilder, IrError, IrResult};

/// The refusal when the value handed back by `build_int_add` is an
/// instruction that is not an `add` — the flag patch would then be setting
/// no-wrap bits on an opcode whose semantics they do not describe.
const NOT_AN_ADD: &str = "int_add_flags: the emitted instruction is not an `add`";

/// The no-overflow flags an integer addition carries.
///
/// `nsw` (no signed wrap) and `nuw` (no unsigned wrap) are independent and
/// cumulative: an induction proven within `[0, hi)` with `hi < TYPE_MAX`
/// carries both, which is the canonical form SCEV / IndVarSimplify match
/// to widen the induction to `i64`.
///
/// A flag the caller cannot prove is not a conservative choice — the
/// result becomes `poison` on overflow, and any branch on that `poison` is
/// immediate UB. Pass [`Self::WRAPPING`] when the proof is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntWrapFlags {
    /// Signed overflow is impossible.
    pub nsw: bool,
    /// Unsigned overflow is impossible.
    pub nuw: bool,
}

impl IntWrapFlags {
    /// No flag — plain two's-complement wrapping, defined on overflow.
    pub const WRAPPING: Self = Self {
        nsw: false,
        nuw: false,
    };
    /// `nsw` alone: no signed overflow, but the operands' sign is not
    /// constrained (an induction that may start negative).
    pub const NSW: Self = Self {
        nsw: true,
        nuw: false,
    };
    /// `nuw` alone: no unsigned overflow, the signed reading unconstrained.
    pub const NUW: Self = Self {
        nsw: false,
        nuw: true,
    };
    /// Both: bounds proven non-negative **and** below the type maximum.
    pub const NSW_NUW: Self = Self {
        nsw: true,
        nuw: true,
    };
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `lhs + rhs` carrying exactly `flags`.
    ///
    /// Scalar only: the flag patch reads the produced value back as an
    /// instruction to check its opcode, and that check is what makes the
    /// patch safe to apply blind. A vector `add` carries the same flags in
    /// LLVM, but no caller needs it and an untested widening of this path
    /// would be an unproven claim.
    ///
    /// When both operands are constants LLVM folds the addition and no
    /// instruction exists to flag; the folded constant is returned as is.
    /// That loses nothing: the flags only ever describe a value the caller
    /// already proved cannot overflow, and a fold of such an addition is
    /// exact.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the emitted instruction is not an `add`;
    /// otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_add_flags(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        flags: IntWrapFlags,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        let sum = self.builder.build_int_add(lhs, rhs, name)?;
        if flags == IntWrapFlags::WRAPPING {
            return Ok(sum);
        }
        let Some(inst) = sum.as_instruction() else {
            // Constant-folded: there is no instruction to annotate.
            return Ok(sum);
        };
        if inst.get_opcode() != InstructionOpcode::Add {
            return Err(IrError::shape(NOT_AN_ADD));
        }
        // SAFETY: `sum` is the value this call just built and has not
        // published; the guard above proves it is a live `add` instruction,
        // which is the domain `LLVMSetNSW` / `LLVMSetNUW` are defined on
        // (they read the instruction's `OverflowingBinaryOperator` view).
        // Setting a flag is a pure annotation: it changes neither the
        // result type, the operand list, nor the ABI, so no other holder of
        // an `IntValue` for this instruction observes a torn write.
        unsafe {
            use inkwell::llvm_sys::core::{LLVMSetNSW, LLVMSetNUW};
            let value_ref = sum.as_value_ref();
            if flags.nsw {
                LLVMSetNSW(value_ref, 1);
            }
            if flags.nuw {
                LLVMSetNUW(value_ref, 1);
            }
        }
        Ok(sum)
    }

    /// `lhs + rhs` with `nsw` alone: signed overflow is poison, so an
    /// induction variable proven in-range keeps the canonical shape SCEV /
    /// IndVarSimplify expect.
    ///
    /// A projection of [`Self::int_add_flags`], not a second path to the same
    /// flag: two builders that both attach `nsw` are two places to change
    /// when the flag's contract does, and one of them will be missed.
    ///
    /// # Errors
    /// See [`Self::int_add_flags`].
    pub fn int_nsw_add(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        self.int_add_flags(lhs, rhs, IntWrapFlags::NSW, name)
    }
}
