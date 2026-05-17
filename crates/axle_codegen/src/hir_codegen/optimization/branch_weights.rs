//! Static `!prof` branch-weight profiles attached to cold-path
//! conditional branches.
//!
//! Audit item 3.1.5. Each profile maps a [`BranchProfile`] variant
//! to a `(taken, not_taken)` weight pair encoded in an LLVM
//! metadata node and stamped onto the matching `br` instruction.
//! LLVM's CFG layout pass uses the weights to push the cold blocks
//! out of the hot path and to seed `cold` / `hot` codegen
//! decisions on the surrounding region.
//!
//! Profiles ship in P1.6 wired to the post-call exception polling
//! site (the `ExceptionUnwind` profile). The other variants
//! (`RuntimeErrorGuard`, `LoopContinuation`, `NullCheck`) are
//! exposed so later commits can attach them at their own sites
//! without rewriting the encoder.

use inkwell::context::Context;
use inkwell::values::InstructionValue;

/// Per-profile branch weight pair. `(true_taken, false_taken)`
/// matches the operand order of `build_conditional_branch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchProfile {
    /// Post-call `axle_has_exception` poll: the throw path is
    /// extremely cold under normal execution. (1 / 2000).
    ExceptionUnwind,
    /// Runtime guards for sdiv/srem INT_MIN / -1, division-by-zero,
    /// `malloc_array` count > 0 — all rare in well-typed code.
    /// (1 / 1000).
    RuntimeErrorGuard,
    /// `while` / `for` back-edge — the continue path dominates the
    /// exit on any non-trivial loop body. (1024 / 1).
    LoopContinuation,
    /// `if (p != null) { … }` after a successful narrowing — the
    /// non-null branch is the common case in idiomatic code.
    /// (256 / 1).
    NullCheck,
    /// `p == null` check on the null-coalesce (`??`) and safe-field
    /// (`?.`) paths — the null branch is the cold one in idiomatic
    /// code (defensive guard for a rare null). The mirror of
    /// [`Self::NullCheck`]: same magnitude, opposite predicate
    /// orientation. (1 / 256).
    NullableRareCheck,
}

impl BranchProfile {
    /// `(taken_when_true, taken_when_false)` weights. The numeric
    /// values are picked to be one-shot informative for the LLVM
    /// branch-prob analysis: ratios well above 1000:1 saturate the
    /// "always cold" classification, which is what we want for
    /// exception/error paths.
    pub const fn weights(self) -> (u32, u32) {
        match self {
            BranchProfile::ExceptionUnwind => (1, 2000),
            BranchProfile::RuntimeErrorGuard => (1, 1000),
            BranchProfile::LoopContinuation => (1024, 1),
            BranchProfile::NullCheck => (256, 1),
            BranchProfile::NullableRareCheck => (1, 256),
        }
    }
}

/// Canonical metadata kind name LLVM looks up to find the
/// branch-weight stream. Centralised so the magic string only
/// lives in one place.
const KIND_PROF: &str = "prof";

/// Attach the `!prof` metadata node corresponding to `profile` onto
/// `branch_inst` (a conditional `br`). Silently no-ops if LLVM's
/// metadata layer rejects the attachment (e.g. the instruction is
/// no longer a terminator); errors are non-fatal — the branch stays
/// valid, just unannotated.
pub(crate) fn attach<'ctx>(
    context: &'ctx Context,
    branch_inst: InstructionValue<'ctx>,
    profile: BranchProfile,
) {
    let (taken, not_taken) = profile.weights();
    let i32_ty = context.i32_type();
    let weights_node = context.metadata_node(&[
        context.metadata_string("branch_weights").into(),
        i32_ty.const_int(taken as u64, false).into(),
        i32_ty.const_int(not_taken as u64, false).into(),
    ]);
    let kind = context.get_kind_id(KIND_PROF);
    branch_inst.set_metadata(weights_node, kind).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_directional() {
        assert_eq!(BranchProfile::ExceptionUnwind.weights(), (1, 2000));
        assert!(BranchProfile::LoopContinuation.weights().0 > 1);
    }

    #[test]
    fn cold_paths_skewed_toward_not_taken() {
        let (taken, not_taken) = BranchProfile::ExceptionUnwind.weights();
        assert!(not_taken > taken * 1000, "exception path must be cold");

        let (taken, not_taken) = BranchProfile::RuntimeErrorGuard.weights();
        assert!(not_taken > taken * 100, "runtime guard must be cold");

        let (taken, not_taken) = BranchProfile::NullableRareCheck.weights();
        assert!(
            not_taken > taken * 100,
            "null-coalesce / safe-field null branch must be cold"
        );
    }

    #[test]
    fn hot_paths_skewed_toward_taken() {
        let (taken, not_taken) = BranchProfile::LoopContinuation.weights();
        assert!(taken > not_taken * 100, "loop back-edge must be hot");

        let (taken, not_taken) = BranchProfile::NullCheck.weights();
        assert!(taken > not_taken * 100, "non-null branch must be hot");
    }
}
