//! Static `!prof` branch-weight profiles attached to cold-path
//! conditional branches.
//!
//! A [`BranchProfile`] maps to a `(taken, not_taken)` weight pair stamped on a
//! `br` as `!prof`, which LLVM's layout pass uses to push cold blocks off the
//! hot path.
//!
//! `NullCheck` encodes "tested as `p != null`, true path hot"; a site whose
//! branch is built on `is_null` attaches via [`attach_flipped`].
//!
//! `UserColdArm` is selected by `HirProgram::cold_if_arms` and
//! `LoopContinuation` is parameterised by `HirLoopMeta::trip_count`: codegen
//! bounds no loop of its own, it turns the stamped bound into a ratio.

use axle_common::abi::llvm_md;
use axle_hir_core::verdict::HirTripCount;

use axle_codegen_llvm_kernel::annotate::MdBuilder;
use axle_codegen_llvm_kernel::ir::{Instruction, Pointer};
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels};

use crate::error::CodegenError;
use crate::ProgramCodegen;

/// Back-edge weight for a loop whose iteration count sema could not bound: a
/// **heuristic, not a claim**, that a hot back-edge is the better guess for an
/// unclassified loop. A proven-short loop is weighted by its own bound. Not in
/// `axle_common::limits`: sema stamps the count, never the weight.
const UNKNOWN_LOOP_BACKEDGE_WEIGHT: u32 = 1024;

/// Against a weight of 1, the post-call exception poll's taken edge.
const EXCEPTION_UNWIND_WEIGHT: u32 = 2000;

/// Against a weight of 1, an edge that is rare in well-typed code and rejoins
/// the flow afterwards: an always-cold user arm, an exhausted arena chunk.
const RARE_EDGE_WEIGHT: u32 = 1000;

/// Against a weight of 1, an edge that leaves the program: the abort of a
/// runtime guard.
///
/// LLVM's block frequencies conserve flow, so an edge that never rejoins takes
/// its probability away from everything after it, once per execution of the
/// guard. A loop guarded on every iteration therefore leaves through its abort
/// with probability `1 - (1 - 1/w)^trip`, and the code after it is weighed
/// as cold: a call there is held to the cold-call-site inline threshold.
/// The weight must strictly exceed the product of the back-edge weights of the
/// loops around the guard, [`UNKNOWN_LOOP_BACKEDGE_WEIGHT`] per level, for the
/// three levels it is sized for: it is twice that product, the widest margin a
/// `u32` weight leaves.
const ABORT_EDGE_WEIGHT: u32 = 1 << 31;

/// A non-null narrowed branch's hot weight, against 1.
const NULL_CHECK_HOT_WEIGHT: u32 = 256;

/// Per-profile branch weight pair. `(true_taken, false_taken)` matches the
/// operand order of `cond_br`, which is the order a region's `branch()` hands
/// back — so a profile attached to a region weights the edge its labels name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchProfile {
    /// Post-call `axle_has_exception` poll: the throw path is extremely cold.
    ExceptionUnwind,
    /// Runtime guards: `INT_MIN / -1`, division by zero, `new_array` count,
    /// bounds. Their abort leaves the program, hence [`ABORT_EDGE_WEIGHT`].
    RuntimeErrorGuard,
    /// A loop back-edge, weighted by `HirLoopMeta::trip_count`: `(bound / 1)`
    /// for a bounded loop, `UNKNOWN_LOOP_BACKEDGE_WEIGHT` otherwise. See
    /// `loop_backedge_weight`.
    LoopContinuation(HirTripCount),
    /// `if (p != null) { … }` after a narrowing: the common case.
    NullCheck,
    /// A user `if` / `else` arm sema proved always-cold (it throws, or calls a
    /// `cold` function, on every path). The true edge is the cold one; a site
    /// whose *else* arm is cold attaches via [`attach_flipped`].
    UserColdArm,
    /// The inlined arena bump overran the chunk, calling out to the runtime
    /// chunk swap (`alloc::arena_inline`): one call per chunk of allocations,
    /// so the coldest edge of a bump-heavy loop. The emission site branches on
    /// the inverse `fits` predicate and attaches via [`attach_flipped`].
    ArenaChunkExhausted,
    /// The release arm of a strong-count decrement. A uniquely owned object
    /// releases every time, so no direction is claimed.
    LastStrongRelease,
}

impl BranchProfile {
    /// `(taken_when_true, taken_when_false)`. Ratios of 1000:1 and above
    /// saturate LLVM's "always cold" classification; `LoopContinuation` alone
    /// is computed (`loop_backedge_weight`).
    pub const fn weights(self) -> (u32, u32) {
        match self {
            BranchProfile::ExceptionUnwind => (1, EXCEPTION_UNWIND_WEIGHT),
            BranchProfile::RuntimeErrorGuard => (1, ABORT_EDGE_WEIGHT),
            BranchProfile::UserColdArm | BranchProfile::ArenaChunkExhausted => {
                (1, RARE_EDGE_WEIGHT)
            }
            BranchProfile::LoopContinuation(trip) => (loop_backedge_weight(trip), 1),
            BranchProfile::NullCheck => (NULL_CHECK_HOT_WEIGHT, 1),
            BranchProfile::LastStrongRelease => (1, 1),
        }
    }
}

/// How hot a loop's back-edge is, against a not-taken weight of 1.
///
/// A loop of `n` iterations visits its header `n + 1` times and leaves on the
/// last, so `(n, 1)` is its profile; sema proves an *upper* bound on `n`, so
/// this is the strongest claim the stamp supports. A bound at or above
/// `UNKNOWN_LOOP_BACKEDGE_WEIGHT` saturates there: a proven-long loop is never
/// weighted hotter than an unclassified one, so a bound only ever cools.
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

pub(crate) fn attach<'ctx>(
    md: MdBuilder<'ctx>,
    branch_inst: Instruction<'ctx>,
    profile: BranchProfile,
) -> Result<(), CodegenError> {
    let (taken, not_taken) = profile.weights();
    stamp(md, branch_inst, taken, not_taken)
}

/// [`attach`] with the weights swapped, for a conditional built on the inverse
/// predicate (`is_null`, where `true` is the cold path).
pub(crate) fn attach_flipped<'ctx>(
    md: MdBuilder<'ctx>,
    branch_inst: Instruction<'ctx>,
    profile: BranchProfile,
) -> Result<(), CodegenError> {
    let (taken, not_taken) = profile.weights();
    stamp(md, branch_inst, not_taken, taken)
}

/// Open the region that runs when `ptr` is not null, its skipped edge weighed
/// cold: the null of a handle or of a `?.` receiver is the rare case.
pub(crate) fn open_rarely_null<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    ptr: Pointer<'ctx>,
    labels: NullGuardLabels<'_>,
) -> Result<NullGuard<'ctx>, CodegenError> {
    let guard = NullGuard::open(&cg.ir(), ptr, labels)?;
    attach_flipped(cg.md(), guard.branch(), BranchProfile::NullCheck)?;
    Ok(guard)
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

    use axle_hir_core::verdict::{ParamAbiAttrs, SlotClass};

    use super::*;

    fn at_most(n: u32) -> HirTripCount {
        HirTripCount::AtMost(NonZeroU32::new(n).expect("test bounds are non-zero"))
    }

    #[test]
    fn weights_are_directional() {
        assert_eq!(
            BranchProfile::ExceptionUnwind.weights(),
            (1, EXCEPTION_UNWIND_WEIGHT)
        );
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

    /// An abort edge never rejoins, so the flow it takes away must stay
    /// negligible however deep the loops it sits in are nested: a guard in a
    /// three-deep nest of unclassified loops runs `UNKNOWN_LOOP_BACKEDGE_WEIGHT`
    /// cubed times per entry.
    #[test]
    fn test_runtime_guard_abort_outweighs_a_three_deep_loop_nest() {
        let (taken, not_taken) = BranchProfile::RuntimeErrorGuard.weights();
        let nest = u64::from(UNKNOWN_LOOP_BACKEDGE_WEIGHT).pow(3);
        assert!(
            u64::from(not_taken) > nest * u64::from(taken),
            "a guard's abort must stay rarer than a three-deep loop nest runs it"
        );
    }

    /// An edge that rejoins the flow loses nothing downstream, so its rarity
    /// stays the moderate one.
    #[test]
    fn test_rejoining_cold_edges_keep_the_moderate_weight() {
        assert_eq!(BranchProfile::UserColdArm.weights(), (1, RARE_EDGE_WEIGHT));
        assert_eq!(
            BranchProfile::ArenaChunkExhausted.weights(),
            (1, RARE_EDGE_WEIGHT)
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
        use axle_hir_core::ids::{HirNodeId, ParamId};
        use axle_hir_core::ty::HirType;

        use axle_hir::expr::{HirExpr, HirExprKind};
        use axle_hir::program::{HirFunction, HirParameter, HirProgram};
        use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

        use crate::test_support::module_ir;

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
                    body_keep: Default::default(),
                    nullability: Default::default(),
                    passing: Default::default(),
                    ..Default::default()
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
                    body_keep: Default::default(),
                    nullability: Default::default(),
                    passing: Default::default(),
                    ..Default::default()
                },
            ],
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp,
                        HirType::String,
                        HirExprKind::NullCoalesce(axle_hir::expr::HirNullCoalesce {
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

        let ir = module_ir(&hir);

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
