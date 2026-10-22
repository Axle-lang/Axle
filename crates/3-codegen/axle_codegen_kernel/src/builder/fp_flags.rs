//! Fast-math flags, and stamping them on the instruction that accepts them.
//!
//! LLVM's bitset ([`FMF.h`](https://llvm.org/doxygen/FMF_8h_source.html)), its
//! opcode restriction and inkwell's `#[repr(transparent)]` wrapper are all
//! LLVM's; none names an Axle concept. What stays outside is the **policy** —
//! which bundle a source-level floating-point mode asks for.
//!
//! Which way it runs: a missing flag costs an optimisation, while a flag the
//! program has not earned lets LLVM assume a NaN or an infinity cannot occur
//! and fold on that, changing what the program computes. So every refusal here
//! resolves to *fewer* flags.

use std::ops::BitOr;

use inkwell::values::FastMathFlags;

use super::sealed::Wraps;
use super::{instruction_of, Instruction, Value};

/// A fast-math bundle, composed from the named flags below.
///
/// A set rather than an enum of bundles: LLVM's flags are independent, and a
/// caller composing `NO_NANS | NO_INFS` should not have to find a name for
/// that pair here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FastMath(u32);

impl FastMath {
    /// No flags — strict IEEE semantics, and what a mode that has proven
    /// nothing must ask for.
    pub const NONE: Self = Self(0);
    /// Reassociation of floating-point operations.
    pub const ALLOW_REASSOC: Self = Self(1 << 0);
    /// No operand or result is a NaN.
    pub const NO_NANS: Self = Self(1 << 1);
    /// No operand or result is an infinity.
    pub const NO_INFS: Self = Self(1 << 2);
    /// The sign of a zero carries no meaning.
    pub const NO_SIGNED_ZEROS: Self = Self(1 << 3);
    /// A division may become a reciprocal multiply.
    pub const ALLOW_RECIPROCAL: Self = Self(1 << 4);
    /// A multiply and an add may fuse.
    pub const ALLOW_CONTRACT: Self = Self(1 << 5);
    /// A libm call may be approximated.
    pub const APPROX_FUNC: Self = Self(1 << 6);

    /// Every flag — what LLVM prints as the `fast` shorthand.
    pub const ALL: Self = Self(
        Self::ALLOW_REASSOC.0
            | Self::NO_NANS.0
            | Self::NO_INFS.0
            | Self::NO_SIGNED_ZEROS.0
            | Self::ALLOW_RECIPROCAL.0
            | Self::ALLOW_CONTRACT.0
            | Self::APPROX_FUNC.0,
    );

    /// `true` when the bundle claims nothing, so stamping it is a no-op the
    /// callers below skip rather than emit.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for FastMath {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Instruction<'_> {
    /// Stamp `flags` on this instruction, if its opcode accepts them.
    ///
    /// Infallible on purpose: an unstamped bundle costs a fold and cannot change a
    /// result, so a caller has nothing to do with a refusal. The opcode check
    /// duplicates one inkwell makes, knowingly — it is what licenses discarding
    /// the `Result`, and it is the half that does not depend on a dependency
    /// continuing to check.
    pub fn stamp_fast_math(self, flags: FastMath) {
        if flags.is_empty() || !self.llvm().can_use_fast_math_flags() {
            return;
        }
        // `FastMathFlags` is a `#[repr(transparent)]` newtype over the same
        // bitset, so this is a cast rather than a re-encoding.
        let _ = self
            .llvm()
            .set_fast_math_flags(FastMathFlags::from_bits_truncate(flags.0));
    }
}

impl Value<'_> {
    /// [`Instruction::stamp_fast_math`] on the instruction behind this value.
    ///
    /// A value with no backing instruction — a constant — accepts no flags and
    /// is left alone, which is why this asks for the instruction rather than
    /// downcasting to one and failing on a constant.
    pub fn stamp_fast_math(self, flags: FastMath) {
        if let Some(inst) = instruction_of(self) {
            inst.stamp_fast_math(flags);
        }
    }
}
