//! Static `!prof` branch-weight profiles attached to cold-path
//! conditional branches.
//!
//! Each profile maps a [`BranchProfile`] variant to a
//! `(taken, not_taken)` weight pair encoded in an LLVM metadata
//! node and stamped onto the matching `br` instruction. LLVM's CFG
//! layout pass uses the weights to push the cold blocks out of the
//! hot path and to seed `cold` / `hot` codegen decisions on the
//! surrounding region.
//!
//! `NullCheck` encodes "branch tested as `p != null`, true path is
//! hot". Sites whose physical branch is built on `is_null` (true =
//! null = cold) attach via [`attach_flipped`].
//!
//! Two profiles carry a sema-stamped payload rather than a fixed pair:
//! `UserColdArm` is selected by `HirProgram::cold_if_arms`, and
//! `LoopContinuation` is *parameterised* by `HirLoopMeta::trip_count`.
//! Codegen bounds no loop of its own (CONV-001) — it reads the bound and
//! turns it into a ratio.

use axle_common::abi::llvm_md;
use axle_hir::HirTripCount;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::ir::Instruction;

use crate::error::CodegenError;

/// Back-edge weight for a loop whose iteration count sema could not
/// bound. It is a **heuristic default, not a claim**: nothing here has
/// established that the continue path dominates the exit, only that
/// weighting the back-edge hot is the better guess for an unclassified
/// loop. A proven-short loop never reaches it — it is weighted by its
/// own bound (see `loop_backedge_weight`).
///
/// Codegen-local, so it is not an `axle_common::limits` entry (CONV-007
/// covers thresholds sema and codegen must *share*; sema never reads
/// this one — it stamps the count, not the weight).
const UNKNOWN_LOOP_BACKEDGE_WEIGHT: u32 = 1024;

/// Per-profile branch weight pair. `(true_taken, false_taken)` matches the
/// operand order of `cond_br`, which is the order a region's `branch()` hands
/// back — so a profile attached to a region weights the edge its labels name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchProfile {
    /// Post-call `axle_has_exception` poll: the throw path is
    /// extremely cold under normal execution. (1 / 2000).
    ExceptionUnwind,
    /// Runtime guards for sdiv/srem INT_MIN / -1, division-by-zero,
    /// `malloc_array` count > 0 — all rare in well-typed code.
    /// (1 / 1000).
    RuntimeErrorGuard,
    /// `while` / `do-while` / `for` back-edge, weighted by what sema
    /// proved about the loop's iteration count
    /// (`hir_analyses::trip_count`, stamped on
    /// `HirLoopMeta::trip_count`). A bounded loop is weighted
    /// `(bound / 1)` — for a literal-bounded range that ratio is the
    /// exact profile, since a loop of `n` iterations visits its header
    /// `n + 1` times and leaves on the last. An unbounded one falls back
    /// to `UNKNOWN_LOOP_BACKEDGE_WEIGHT`. See `loop_backedge_weight`.
    LoopContinuation(HirTripCount),
    /// `if (p != null) { … }` after a successful narrowing — the
    /// non-null branch is the common case in idiomatic code.
    /// (256 / 1).
    NullCheck,
    /// A user `if` / `else` arm sema proved always-cold — it leaves via
    /// `throw`, or unconditionally calls a `cold` function, on every path
    /// (`hir_analyses::cold_fn`). The true edge is the cold one; a site
    /// whose *else* arm is the cold one attaches via [`attach_flipped`].
    /// (1 / 1000).
    UserColdArm,
    /// The inlined arena bump pointer overran the active chunk, so the
    /// allocation must call out to the runtime's chunk-swap slow path
    /// (`alloc::arena_inline`). Exhaustion costs one call per chunk's
    /// worth of allocations, and a scope-marked arena rewinds the cursor
    /// on exit rather than consuming a fresh chunk — so on a bump-heavy
    /// loop this is the coldest edge in the function. The true edge is
    /// the exhausted (cold) one; the emission site branches on the
    /// inverse `fits` predicate and attaches via [`attach_flipped`].
    /// (1 / 1000).
    ArenaChunkExhausted,
    /// The release arm of a strong-count decrement. A uniquely owned object
    /// releases every time, so no direction is claimed. (1 / 1).
    LastStrongRelease,
}

impl BranchProfile {
    /// `(taken_when_true, taken_when_false)` weights. The tabulated
    /// values are picked to be one-shot informative for the LLVM
    /// branch-prob analysis: ratios well above 1000:1 saturate the
    /// "always cold" classification, which is what we want for
    /// exception/error paths.
    ///
    /// `LoopContinuation` is the one profile whose weight is computed
    /// rather than tabulated — it is a function of the trip-count bound
    /// sema stamped on the loop (see `loop_backedge_weight`).
    pub const fn weights(self) -> (u32, u32) {
        match self {
            BranchProfile::ExceptionUnwind => (1, 2000),
            BranchProfile::RuntimeErrorGuard => (1, 1000),
            BranchProfile::LoopContinuation(trip) => (loop_backedge_weight(trip), 1),
            BranchProfile::NullCheck => (256, 1),
            BranchProfile::UserColdArm => (1, 1000),
            BranchProfile::ArenaChunkExhausted => (1, 1000),
            BranchProfile::LastStrongRelease => (1, 1),
        }
    }
}

/// How hot a loop's back-edge is, against a not-taken weight of 1.
///
/// A loop that runs `n` times visits its header `n + 1` times and takes
/// the exit edge on the last, so `(n, 1)` is that loop's profile. Sema
/// proves an *upper* bound on `n`, which makes `(n, 1)` an upper bound
/// on how hot the back-edge can be — the strongest statement the stamp
/// supports, and never more than it supports.
///
/// A bound at or above `UNKNOWN_LOOP_BACKEDGE_WEIGHT` saturates there,
/// so a proven-long loop is never weighted *hotter* than an unclassified
/// one. That keeps the whole mechanism a one-directional refinement:
/// every loop is weighted either exactly as it was before the stamp
/// existed, or strictly less hot because a bound was proven.
const fn loop_backedge_weight(trip: HirTripCount) -> u32 {
    match trip {
        HirTripCount::Unknown => UNKNOWN_LOOP_BACKEDGE_WEIGHT,
        HirTripCount::AtMost(n) => {
            let n = n.get();
            if n < UNKNOWN_LOOP_BACKEDGE_WEIGHT {
                n
            } else {
                UNKNOWN_LOOP_BACKEDGE_WEIGHT
            }
        }
    }
}

/// Attach the `!prof` metadata node corresponding to `profile` onto
/// `branch_inst` (a conditional `br`).
pub(in crate::hir_codegen) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    branch_inst: Instruction<'ctx>,
    profile: BranchProfile,
) -> Result<(), CodegenError> {
    let (taken, not_taken) = profile.weights();
    stamp(md, branch_inst, taken, not_taken)
}

/// Like [`attach`] but with the (true, false) weights swapped. Used
/// at sites whose conditional was built on the inverse predicate
/// (e.g. `is_null` where `cond=true` is the cold null path).
pub(in crate::hir_codegen) fn attach_flipped<'ctx>(
    md: MdBuilder<'ctx>,
    branch_inst: Instruction<'ctx>,
    profile: BranchProfile,
) -> Result<(), CodegenError> {
    let (taken, not_taken) = profile.weights();
    stamp(md, branch_inst, not_taken, taken)
}

fn stamp<'ctx>(
    md: MdBuilder<'ctx>,
    branch_inst: Instruction<'ctx>,
    taken: u32,
    not_taken: u32,
) -> Result<(), CodegenError> {
    md.stamp_node(
        branch_inst,
        llvm_md::KIND_PROF,
        md.branch_weights(taken, not_taken),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use axle_hir::{ParamAbiAttrs, SlotClass};

    use super::*;

    fn at_most(n: u32) -> HirTripCount {
        HirTripCount::AtMost(NonZeroU32::new(n).expect("test bounds are non-zero"))
    }

    #[test]
    fn weights_are_directional() {
        assert_eq!(BranchProfile::ExceptionUnwind.weights(), (1, 2000));
        assert!(
            BranchProfile::LoopContinuation(HirTripCount::Unknown)
                .weights()
                .0
                > 1
        );
    }

    /// An unclassified loop must come out byte-for-byte unchanged by the
    /// trip-count stamp. This is the refinement's whole claim: if this moves,
    /// every unproven loop in the program moved with it.
    #[test]
    fn test_loop_continuation_unknown_trip_keeps_the_untightened_weight() {
        assert_eq!(
            BranchProfile::LoopContinuation(HirTripCount::Unknown).weights(),
            (UNKNOWN_LOOP_BACKEDGE_WEIGHT, 1)
        );
    }

    /// `for i of 0..4`: four body visits, one exit. `(4, 1)` is not an
    /// approximation of that profile, it is that profile.
    #[test]
    fn test_loop_continuation_small_trip_is_weighted_by_its_bound() {
        assert_eq!(
            BranchProfile::LoopContinuation(at_most(4)).weights(),
            (4, 1)
        );
        assert_eq!(
            BranchProfile::LoopContinuation(at_most(1)).weights(),
            (1, 1)
        );
    }

    /// The negative case: a bound at or past the default saturates
    /// instead of climbing past it, so proving a loop *long* can never
    /// make it hotter than leaving it unproven would have.
    #[test]
    fn test_loop_continuation_large_trip_saturates_at_the_default() {
        assert_eq!(
            BranchProfile::LoopContinuation(at_most(UNKNOWN_LOOP_BACKEDGE_WEIGHT)).weights(),
            (UNKNOWN_LOOP_BACKEDGE_WEIGHT, 1)
        );
        assert_eq!(
            BranchProfile::LoopContinuation(at_most(u32::MAX)).weights(),
            (UNKNOWN_LOOP_BACKEDGE_WEIGHT, 1)
        );
        assert_eq!(
            BranchProfile::LoopContinuation(at_most(UNKNOWN_LOOP_BACKEDGE_WEIGHT - 1)).weights(),
            (UNKNOWN_LOOP_BACKEDGE_WEIGHT - 1, 1),
            "a bound just under the default is still carried exactly"
        );
    }

    #[test]
    fn cold_paths_skewed_toward_not_taken() {
        let (taken, not_taken) = BranchProfile::ExceptionUnwind.weights();
        assert!(not_taken > taken * 1000, "exception path must be cold");

        let (taken, not_taken) = BranchProfile::RuntimeErrorGuard.weights();
        assert!(not_taken > taken * 100, "runtime guard must be cold");
    }

    /// The release arm is not an error path.
    #[test]
    fn test_last_strong_release_is_not_weighted_cold() {
        let (taken, not_taken) = BranchProfile::LastStrongRelease.weights();
        assert!(taken >= not_taken, "the release arm is not the cold edge");
        let (guard_taken, guard_not_taken) = BranchProfile::RuntimeErrorGuard.weights();
        assert!(
            u64::from(taken) * u64::from(guard_not_taken)
                > u64::from(not_taken) * u64::from(guard_taken),
            "the release arm must be likelier than an underflow abort"
        );
    }

    #[test]
    fn hot_paths_skewed_toward_taken() {
        let (taken, not_taken) = BranchProfile::LoopContinuation(HirTripCount::Unknown).weights();
        assert!(taken > not_taken * 100, "loop back-edge must be hot");

        let (taken, not_taken) = BranchProfile::NullCheck.weights();
        assert!(taken > not_taken * 100, "non-null branch must be hot");
    }

    /// `attach_flipped` must IR-stamp the (true, false) pair swapped
    /// vs `attach` for the same profile. Locks the API for sites
    /// built on `is_null` (cold-when-true) such as `??` and `?.`.
    #[test]
    fn flipped_attachment_emits_inverse_weights_in_ir() {
        use axle_common::OwnershipKind;
        use axle_diagnostics::Span;
        use axle_hir::{
            HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram,
            HirStmt, HirStmtKind, HirType, ParamId,
        };

        use crate::Compiler;

        let sp = Span::dummy();
        let f = HirFunction {
            name: "coalesce".into(),
            params: vec![
                HirParameter {
                    id: ParamId::new(0),
                    name: "p".into(),
                    ty: HirType::Nullable(Box::new(HirType::String)),
                    ownership: OwnershipKind::Borrowed,
                    span: sp,
                    slot_class: SlotClass::Direct,
                    abi_attrs: ParamAbiAttrs::default(),
                    container_move: Default::default(),
                    rc_convention: Default::default(),
                    nullability: Default::default(),
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "fallback".into(),
                    ty: HirType::String,
                    ownership: OwnershipKind::Borrowed,
                    span: sp,
                    slot_class: SlotClass::Direct,
                    abi_attrs: ParamAbiAttrs::default(),
                    container_move: Default::default(),
                    rc_convention: Default::default(),
                    nullability: Default::default(),
                },
            ],
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp,
                        HirType::String,
                        HirExprKind::NullCoalesce(axle_hir::HirNullCoalesce {
                            lhs: Box::new(HirExpr::new(
                                HirNodeId::new(1),
                                sp,
                                HirType::Nullable(Box::new(HirType::String)),
                                HirExprKind::Param(ParamId::new(0)),
                            )),
                            rhs: Box::new(HirExpr::new(
                                HirNodeId::new(2),
                                sp,
                                HirType::String,
                                HirExprKind::Param(ParamId::new(1)),
                            )),
                            branchless: false,
                        }),
                    ))),
                    sp,
                )],
                sp,
            ),
            effective_return_type: HirType::String,
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);

        let ir = Compiler::new("nc")
            .compile_hir_to_ir_str(&hir)
            .expect("must compile");

        let (taken, not_taken) = BranchProfile::NullCheck.weights();
        let expected = format!("!\"branch_weights\", i32 {}, i32 {}", not_taken, taken);
        assert!(
            ir.contains(&expected),
            "expected flipped branch_weights `{}`; IR:\n{}",
            expected,
            ir
        );
    }
}
