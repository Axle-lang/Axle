//! The tour loop: seed from the call sites, re-interpret, publish, repeat until a
//! tour grows nothing.
//!
//! Entry: a program a final binary is built from, after `range` filled
//! `nonneg_values`. Exit: `nonneg_values`, `loop_guard_ranges` and
//! `fn_return_bounds` extended with everything the tours proved. What one tour
//! hands the next lives in [`SeedingTours`], which lives exactly as long as one
//! [`run`]; no pass runs between two tours, which is what keeps what it remembers
//! valid.

use std::collections::HashMap;

use axle_hir_core::ids::HirNodeId;
use axle_interval::Interval;

use axle_hir::program::{HirLoopGuardRanges, HirProgram};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;

use super::plan::SeedingPlan;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::range::{self, CalleeSummaries};
use crate::hir_analyses::return_summary::ReturnSummaries;

/// How many times the seeding is repeated — a bound on call-chain depth, not on
/// convergence: the loop stops as soon as a tour adds nothing. Each tour carries
/// the fact one call **hop** further, and costs one extra `range` interpretation
/// of the newly-seeded functions.
const MAX_SEED_TOURS: u32 = 8;

/// Seed the integer parameters of every fully-visible function from their call
/// sites, repeatedly, and merge the resulting internal non-negativity marks into
/// [`HirProgram::nonneg_values`]. A no-op for a non-binary / stdlib-blob
/// compilation, or a program with no stampable parameter.
///
/// A parameter can be proven only once its *caller's* has been, so one tour
/// reaches one hop from a proven argument. Repeating is monotone-safe — a seed is
/// applied only on proof and `nonneg_values` only grows, so a later tour adds
/// seeds but never invalidates an earlier one — and [`MAX_SEED_TOURS`] bounds the
/// work, never the correctness. A cap exhausted without convergence stays sound
/// for the same reason: a missed division keeps its signed lowering and guards,
/// and only optimisation is lost.
pub(crate) fn run(program: &mut HirProgram) {
    if program.is_stdlib_build {
        return;
    }
    let Some(mut tours) = SeedingTours::of(program) else {
        return;
    };
    iterate_to_fixpoint(FactCounts::of(program), MAX_SEED_TOURS, |_| {
        tours.run_one(program);
        FactCounts::of(program)
    });
}

/// The convergence state of [`run`]: how many non-negativity marks and how many
/// return summaries the program carries — either can unlock the other on the next
/// tour. A tour that grows neither has nothing left to derive from the facts it
/// can see.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FactCounts {
    marks: usize,
    summaries: usize,
}

impl FactCounts {
    fn of(program: &HirProgram) -> Self {
        Self {
            marks: program.nonneg_values.len(),
            summaries: program.fn_return_bounds.len(),
        }
    }
}

/// What the tours of one run carry from one tour to the next: the completeness
/// oracle and the shape of the program, both read once, and the summary table
/// that remembers what each function was derived from.
struct SeedingTours {
    enumerated: EnumeratedCalls,
    plan: SeedingPlan,
    summaries: ReturnSummaries,
}

impl SeedingTours {
    /// The tours of `program`, or `None` when it is not a final binary.
    ///
    /// Only a final binary makes "all callers are the visible direct calls" a
    /// premise: codegen stamps LLVM-internal linkage on every other user function
    /// only then, and a library compilation sees none of its callers.
    fn of(program: &HirProgram) -> Option<Self> {
        let is_final_binary = program
            .functions
            .iter()
            .any(|f| f.is_program_entry() && !f.is_native);
        // The call graph does not change across tours, so the completeness answer
        // is computed once and re-read.
        is_final_binary.then(|| Self {
            enumerated: EnumeratedCalls::build(program),
            plan: SeedingPlan::of(program),
            summaries: ReturnSummaries::of(program),
        })
    }

    /// One seeding tour: compute every parameter seed from the current facts,
    /// re-interpret the bodies that can consume one, and publish the return
    /// summaries the next tour reads.
    ///
    /// The seeds are computed in full, under a shared borrow, before any body is
    /// touched, so the re-interpretation can take `&mut` on each function in turn;
    /// node ids are program-globally unique, so the per-function marks merge flat.
    /// A function with no seed row reads its parameters as ⊤ — the conservative
    /// fact — and the callers of a summarised callee land there. One snapshot of
    /// the summaries serves the whole tour: only the final publication writes them.
    fn run_one(&mut self, program: &mut HirProgram) {
        let seeds = self.plan.param_seeds(program, &self.enumerated);
        let known = CalleeSummaries::of(program);
        if seeds.is_empty() && known.is_empty() {
            // Nothing to seed and nothing to consume, but a summary can still be
            // derived from the bodies as they are — the first one ever published
            // comes from here. Leaving the counts untouched when none is derivable
            // is what tells the engine this is the fixpoint.
            self.summaries.publish(program, self.plan.callees(), &known);
            return;
        }
        let mut new_marks: HashMap<HirNodeId, Interval> = HashMap::new();
        let mut new_guards: HashMap<HirNodeId, HirLoopGuardRanges> = HashMap::new();
        for fid in self.plan.bodies_to_reinterpret(program, &seeds, &known) {
            let param_seeds = seeds.get(&fid).cloned().unwrap_or_default();
            if let Some(f) = program.functions.get_mut(fid.0 as usize) {
                let marks = range::interpret_with_param_seeds(f, param_seeds, &known);
                new_marks.extend(marks.nonneg);
                new_guards.extend(marks.loop_guards);
            }
        }
        program.extend_nonneg_values(new_marks);
        program.extend_loop_guard_ranges(new_guards);
        self.summaries.publish(program, self.plan.callees(), &known);
    }
}
