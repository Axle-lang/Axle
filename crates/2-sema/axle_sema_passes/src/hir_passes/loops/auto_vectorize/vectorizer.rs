//! The rewrite's carrier: what one function's loops are rewritten with, the
//! target the engine plans for, and the one door from a loop to its rewrite.

use axle_common::{limits, SimdCapabilities};
use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::verdict::FpMode;

use axle_hir::program::{HirLocal, NodeIdAllocator};
use axle_hir::stmt::HirStmt;

use axle_sema_facts::place::counts::BufferCounts;
use axle_sema_kernel::pass::Changed;
use axle_sema_kernel::vectorize::{self, Contraction, Plan, Reassociation, Tail, Target, Verdict};

use super::refusal::Refusal;
use crate::hir_passes::idioms::array_idioms::alias::AliasMap;

/// A loop rewritten, and the journal's account of what was built.
pub(super) struct Rewrite {
    pub(super) stmt: HirStmt,
    pub(super) detail: String,
}

impl Rewrite {
    /// The account of `plan`: the lane count, how the remainder is covered, and
    /// what else the plan decided about this loop — a reduction split across
    /// accumulators, fused multiply-adds, conditions held as masks.
    fn account_of(plan: &Plan) -> String {
        let remainder = match plan.tail {
            Tail::Empty => "no remainder",
            Tail::Scalar => "a scalar residual",
            Tail::Overlap(_) => "an overlapping final vector",
        };

        let mut detail = format!(
            "rewritten into a vector main loop of {} lanes with {remainder}",
            plan.lanes
        );

        if plan.accumulators > 1 {
            detail.push_str(&format!(
                ", its reduction split across {} accumulators",
                plan.accumulators
            ));
        }

        if !plan.fused.is_empty() {
            detail.push_str(", its multiply-adds fused");
        }

        match plan.masks.count() {
            0 => {}
            1 => detail.push_str(", its conditions computed as 1 mask"),
            masks => detail.push_str(&format!(", its conditions computed as {masks} masks")),
        }

        detail
    }
}

pub(super) struct Vectorizer<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    pub(super) locals: &'a mut Vec<HirLocal>,
    /// The function being walked — the site every record this pass files names.
    pub(super) function: FunctionId,
    /// The counts this pass may read as a length: the door
    /// [`BufferCounts::of_function`] builds over the bindings the body never
    /// re-binds, a parameter's grant included. Read once at entry: the raw
    /// `static_buf_count` also carries a re-bound local's count, which the
    /// door withholds.
    pub(super) counts: BufferCounts,
    /// Which buffers of the function are provably different allocations.
    pub(super) aliases: &'a AliasMap,
    /// Next free `LocalId.0` for this function, seeded past the ids that
    /// carry no `HirLocal` (the `for-of` inductions). Published back onto
    /// `HirFunction::next_local_id` when the walk ends.
    pub(super) next_local: u32,
    /// What the target executes: the register width planned for, and whether a
    /// multiply and an add may fuse.
    pub(super) caps: SimdCapabilities,
    /// Floating-point contract of the function being rewritten. `Contract`
    /// (the default) permits fusing a multiply-add into one `fma`; only `Fast`
    /// permits reassociating a float reduction.
    pub(super) fp_mode: FpMode,
    /// [`Changed::Yes`] once a loop of this function has been replaced.
    pub(super) rewrote: Changed,
}

impl Vectorizer<'_> {
    /// What the engine plans against: the machine and the function's float contract.
    pub(super) fn target(&self) -> Target {
        let contraction = match self.caps.has_fma && self.fp_mode != FpMode::Strict {
            true => Contraction::Fuse,
            false => Contraction::Keep,
        };

        let reassociation = match self.fp_mode == FpMode::Fast {
            true => Reassociation::Allowed,
            false => Reassociation::Forbidden,
        };
        Target {
            widest_register_bits: self.caps.max_lane_bits(),
            narrowest_register_bits: limits::SIMD_BASELINE_LANE_BITS,
            min_trip_count: limits::AUTOVEC_MIN_TRIP_COUNT,
            max_accumulators: limits::AUTOVEC_REDUCTION_ACCUMULATORS,
            contraction,
            reassociation,
        }
    }

    /// The next id of the function, taken. `None` when the `u32` id space is
    /// exhausted: checked, so a fresh id never aliases a live one.
    pub(super) fn fresh_local_id(&mut self) -> Option<LocalId> {
        let id = LocalId::new(self.next_local);
        self.next_local = self.next_local.checked_add(1)?;
        Some(id)
    }

    /// The vector form of the loop at `stmts[at]`, or the one reason it stays
    /// as it is. The statements before it are read too: a `while` is counted
    /// by the counter declared just above it.
    ///
    /// Describe the loop, ask the engine, build what it planned: the pass holds
    /// no second opinion on whether a loop vectorises. A refusal changes
    /// nothing, the induction id the entry door took included.
    pub(super) fn try_vectorize_at(
        &mut self,
        stmts: &[HirStmt],
        at: usize,
    ) -> Result<Rewrite, Refusal> {
        let next_before = self.next_local;
        let attempt = self.attempt_at(stmts, at);

        if attempt.is_err() {
            self.next_local = next_before;
        }
        attempt
    }

    fn attempt_at(&mut self, stmts: &[HirStmt], at: usize) -> Result<Rewrite, Refusal> {
        let entered = self.enter_at(stmts, at)?;
        match vectorize::plan(&entered.description, &self.target()) {
            Verdict::Vectorise(plan) => {
                let detail = Rewrite::account_of(&plan);
                let stmt = self.leave(entered, plan)?;
                Ok(Rewrite { stmt, detail })
            }
            Verdict::Refuse(reason) => Err(Refusal::of(reason)),
        }
    }
}
