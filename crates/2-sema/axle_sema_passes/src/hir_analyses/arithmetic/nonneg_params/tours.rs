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

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};
use axle_interval::Interval;

use axle_hir::program::{HirLoopGuardRanges, HirProgram};

use axle_sema_kernel::dataflow::iterate_to_fixpoint;
use axle_sema_kernel::dataflow::last_inputs::LastInputs;

use super::plan::SeedingPlan;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::range::{self, CalleeSummaries};
use crate::hir_analyses::return_summary::ReturnSummaries;

/// How many times the seeding is repeated — a bound on call-chain depth, not on
/// convergence: the loop stops as soon as a tour adds nothing. Each tour carries
/// the fact one call **hop** further, and costs one extra `range` interpretation
/// of the bodies it reaches.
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

/// Everything the interpretation of one body reads that a tour can grow.
///
/// The summaries matter as much as the seeds. One is consumed at the call site, and
/// the caller need not have a seed of its own: `main` never does, its callers being
/// outside the program, and `main` is where a driver loop threading `s = mix(s)`
/// usually lives.
#[derive(PartialEq)]
struct BodyInputs {
    /// The proven interval of each seeded parameter; an absent one reads ⊤.
    seeds: HashMap<ParamId, Interval>,
    summaries: CalleeSummaries,
}

/// What the tours of one run carry from one tour to the next: what is read of the
/// program once, and what each body was last read under.
struct SeedingTours {
    enumerated: EnumeratedCalls,
    plan: SeedingPlan,
    declared: CalleeSummaries,
    interpreted_under: LastInputs<FunctionId, BodyInputs>,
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
        is_final_binary.then(|| {
            let declared = CalleeSummaries::declared_windows_of(program);
            Self {
                enumerated: EnumeratedCalls::build(program),
                plan: SeedingPlan::of(program),
                interpreted_under: Self::after_range(program, &declared),
                declared,
                summaries: ReturnSummaries::of(program),
            }
        })
    }

    /// Where `range` left every body: interpreted under no seed and no summary, so
    /// a body the tours prove nothing new for is never read again.
    fn after_range(
        program: &HirProgram,
        declared: &CalleeSummaries,
    ) -> LastInputs<FunctionId, BodyInputs> {
        LastInputs::after(program.functions.iter().map(|f| {
            let inputs = BodyInputs {
                seeds: HashMap::new(),
                summaries: declared.clone(),
            };
            (f.id, inputs)
        }))
    }

    /// One seeding tour: compute every parameter seed from the current facts,
    /// re-interpret the bodies whose inputs moved, and publish the return summaries
    /// the next tour reads.
    ///
    /// The seeds are computed in full, under a shared borrow, before any body is
    /// touched, so the re-interpretation can take `&mut` on each function in turn;
    /// node ids are program-globally unique, so the per-function marks merge flat.
    /// One snapshot of the summaries serves the whole tour: only the final
    /// publication writes them.
    fn run_one(&mut self, program: &mut HirProgram) {
        let mut seeds = self.plan.param_seeds(program, &self.enumerated);
        let known = self.declared.refreshed_from(program);
        let callees = self.plan.callees();

        let mut new_marks: HashMap<HirNodeId, Interval> = HashMap::new();
        let mut new_guards: HashMap<HirNodeId, HirLoopGuardRanges> = HashMap::new();
        for f in &mut program.functions {
            let inputs = BodyInputs {
                seeds: seeds.remove(&f.id).unwrap_or_default(),
                summaries: known.read_by(f.id, callees),
            };
            let Some(inputs) = self.interpreted_under.moved(f.id, inputs) else {
                continue;
            };
            let marks =
                range::interpret_with_param_seeds(f, inputs.seeds.clone(), &inputs.summaries);
            new_marks.extend(marks.nonneg);
            new_guards.extend(marks.loop_guards);
        }

        program.extend_nonneg_values(new_marks);
        program.extend_loop_guard_ranges(new_guards);
        self.summaries.publish(program, callees, &known);
    }
}
