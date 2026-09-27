//! Integer arithmetic and truncation carrying LLVM's no-wrap flags (`nsw` / `nuw`).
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

use super::sealed::Wraps;
use super::{FnBuilder, Int, IntRepr, IrError, IrResult};

/// The refusal when the value handed back by the builder is an instruction of
/// another opcode than the one asked for — the flag patch would then be setting
/// no-wrap bits on an operation whose semantics they do not describe.
const NOT_THE_OPERATION: &str =
    "int_arith_flags: the emitted instruction is not the operation asked for";

/// The same refusal for [`FnBuilder::int_truncate_flags`]. LLVM gives a `trunc`
/// the same `nuw` / `nsw` bits, so the patch is the same and so is the
/// obligation to check the opcode before applying it.
const NOT_A_TRUNC: &str = "int_truncate_flags: the emitted instruction is not a `trunc`";

/// A target at least as wide as the source is not a truncation, and asking for
/// one is a fault in the call: `build_int_truncate` would assemble something
/// else and the opcode guard below would then report a shape violation for a
/// mistake made one line earlier. Checked before anything is emitted, so the
/// refusal names the cause instead of its consequence.
const TRUNC_NOT_NARROWING: &str = "int_truncate_flags: the target is not narrower than the source";

/// The no-overflow flags an integer addition or truncation carries.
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

/// The integer operations a caller flags. Only `+` and `-`: a claim about one
/// operation rests on the signs of its operands, and a product or a shift can
/// wrap onto any value, so no sign argument reaches them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlaggedOp {
    /// `lhs + rhs`.
    Add,
    /// `lhs - rhs`.
    Sub,
}

impl FlaggedOp {
    fn opcode(self) -> InstructionOpcode {
        match self {
            FlaggedOp::Add => InstructionOpcode::Add,
            FlaggedOp::Sub => InstructionOpcode::Sub,
        }
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `lhs <op> rhs` carrying exactly `flags`.
    ///
    /// Scalar only: the flag patch reads the produced value back as an
    /// instruction to check its opcode, and that check is what makes the
    /// patch safe to apply blind. A vector operation carries the same flags in
    /// LLVM, but no caller needs it and an untested widening of this path
    /// would be an unproven claim.
    ///
    /// When both operands are constants LLVM folds the operation and no
    /// instruction exists to flag; the folded constant is returned as is.
    /// That loses nothing: the flags only ever describe a value the caller
    /// already proved cannot overflow, and a fold of such an operation is
    /// exact.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the emitted instruction is not `op`;
    /// otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_arith_flags(
        &self,
        op: FlaggedOp,
        lhs: Int<'ctx>,
        rhs: Int<'ctx>,
        flags: IntWrapFlags,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let (l, r) = (lhs.llvm(), rhs.llvm());
        let value = self
            .emit::<Int<'ctx>>(|b| match op {
                FlaggedOp::Add => b.build_int_add(l, r, name),
                FlaggedOp::Sub => b.build_int_sub(l, r, name),
            })?
            .llvm();
        set_wrap_flags(value, op.opcode(), flags, NOT_THE_OPERATION)?;
        Ok(Int::wrap(value))
    }

    /// `value` truncated to `to`, carrying exactly `flags`.
    ///
    /// A truncation is the one cast that can lose information, and the flags are
    /// how a caller says it does not: `nsw` claims the signed value survives the
    /// narrower width, `nuw` the unsigned one. What that buys is the fold of a
    /// **round trip** — `sext (trunc nsw x)` is `x`, `zext (trunc nuw x)` is `x`
    /// — and the round trip is exactly what an API narrower than its caller's
    /// values produces once inlining brings the two together. Without a flag the
    /// pair survives every pipeline, because nothing in the IR says the high bits
    /// were not needed.
    ///
    /// A flag the caller has not proven is undefined behaviour, not a missed
    /// optimisation: the truncated value becomes poison for every use. So the
    /// proof belongs upstream (sema's interval domain) and this only transcribes
    /// it.
    ///
    /// Scalar only, and constant-folded operands return unflagged, both for the
    /// reasons [`Self::int_arith_flags`] gives.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the emitted instruction is not a `trunc`;
    /// otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_truncate_flags(
        &self,
        value: Int<'ctx>,
        to: IntRepr<'ctx>,
        flags: IntWrapFlags,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let (from_bits, to_bits) = (value.bits(), to.bits());
        if to_bits >= from_bits {
            return Err(IrError::illegal_argument(
                TRUNC_NOT_NARROWING,
                format!("i{from_bits} -> i{to_bits}"),
            ));
        }
        let narrowed = self
            .builder
            .build_int_truncate(value.llvm(), to.llvm(), name)?;
        set_wrap_flags(narrowed, InstructionOpcode::Trunc, flags, NOT_A_TRUNC)?;
        Ok(Int::wrap(narrowed))
    }

    /// `lhs + rhs` with `nsw` alone: signed overflow is poison, so an
    /// induction variable proven in-range keeps the canonical shape SCEV /
    /// IndVarSimplify expect.
    ///
    /// A projection of [`Self::int_arith_flags`], not a second path to the same
    /// flag: two builders that both attach `nsw` are two places to change
    /// when the flag's contract does, and one of them will be missed.
    ///
    /// # Errors
    /// See [`Self::int_arith_flags`].
    pub fn int_nsw_add(&self, lhs: Int<'ctx>, rhs: Int<'ctx>, name: &str) -> IrResult<Int<'ctx>> {
        self.int_arith_flags(FlaggedOp::Add, lhs, rhs, IntWrapFlags::NSW, name)
    }
}

/// Set `flags` on `value`, the instruction a caller just built as `opcode`,
/// refusing with `refusal` when it is another instruction.
///
/// A constant-folded value has no instruction to annotate and is left as is:
/// the flags only describe a value already proven exact, and its fold is exact.
fn set_wrap_flags(
    value: IntValue<'_>,
    opcode: InstructionOpcode,
    flags: IntWrapFlags,
    refusal: &'static str,
) -> IrResult<()> {
    if flags == IntWrapFlags::WRAPPING {
        return Ok(());
    }
    let Some(inst) = value.as_instruction() else {
        return Ok(());
    };
    if inst.get_opcode() != opcode {
        return Err(IrError::shape(refusal));
    }
    // SAFETY: `value` is the instruction the caller just built and has not
    // published, and the guard above proves it is `opcode` — an `add` or a
    // `sub` (a `FlaggedOp`) or a `trunc`, each of which LLVM 21 gives the
    // `nuw` / `nsw` bits `LLVMSetNSW` / `LLVMSetNUW` set through
    // `Instruction::setHasNoSignedWrap`. Setting a flag is a pure annotation:
    // it changes neither the result type, the operands nor the ABI, so no
    // other holder of an `IntValue` for this instruction observes a torn write.
    unsafe {
        use inkwell::llvm_sys::core::{LLVMSetNSW, LLVMSetNUW};
        let value_ref = value.as_value_ref();
        if flags.nsw {
            LLVMSetNSW(value_ref, 1);
        }
        if flags.nuw {
            LLVMSetNUW(value_ref, 1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::*;
    use crate::calls::FnParams;
    use crate::ir::{Context, Value};

    /// The round trip that makes the flag more than a hope: build a flagged
    /// `trunc`, print the function, and read the flag back off the text.
    ///
    /// A spelling LLVM does not honour is **silent** — `LLVMSetNSW` would leave
    /// the instruction exactly as it was, every caller would keep believing the
    /// claim was recorded, and the fold it exists to unlock would simply never
    /// happen with nothing to grep for. This is the only test that can tell the
    /// two apart.
    fn trunc_text(flags: IntWrapFlags) -> String {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let builder = ctx.open_builder();
        let i64_ty = ctx.types().int(IntBits::B64);
        let i32_ty = ctx.types().int(IntBits::B32);
        let f = module.declare_function("f", FnParams::new().and(i64_ty).fn_type(i32_ty), None);
        let fb = builder.ir();
        fb.position(fb.append_in(f, "entry"));
        let x = f
            .param(0)
            .and_then(Value::as_int)
            .expect("f has one i64 param");
        let narrowed = fb
            .int_truncate_flags(x, i32_ty, flags, "n")
            .expect("the truncation is emitted");
        fb.ret(Some(narrowed.into()))
            .expect("the return is emitted");
        f.text()
    }

    #[test]
    fn test_int_truncate_flags_nsw_reaches_the_emitted_instruction() {
        let ir = trunc_text(IntWrapFlags::NSW);
        assert!(
            ir.contains("trunc nsw"),
            "`nsw` on a trunc must survive to the printed IR — a spelling LLVM \
             ignores records nothing:\n{ir}"
        );
    }

    #[test]
    fn test_int_truncate_flags_both_reach_the_emitted_instruction() {
        let ir = trunc_text(IntWrapFlags::NSW_NUW);
        assert!(
            ir.contains("nsw") && ir.contains("nuw"),
            "both flags are independent and cumulative on a trunc:\n{ir}"
        );
    }

    /// The unflagged form must stay unflagged: a caller with no proof must not
    /// get a claim it did not make.
    #[test]
    fn test_int_truncate_flags_wrapping_carries_no_flag() {
        let ir = trunc_text(IntWrapFlags::WRAPPING);
        assert!(
            !ir.contains("nsw") && !ir.contains("nuw"),
            "an unproven truncation carries no no-wrap claim:\n{ir}"
        );
    }
}
