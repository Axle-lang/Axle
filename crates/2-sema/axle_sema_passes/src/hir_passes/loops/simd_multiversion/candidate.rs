//! Which functions get an `x86-64-v3` copy, which an `x86-64-v4` copy, and
//! which of those the switches enter.
//!
//! Two kinds of copy per level, one rule between them: no call crosses two
//! levels with a vector the levels pass in different registers. A v3 body
//! passes a 256-bit vector in one `ymm` where a build-level body expects two
//! `xmm` halves ([`HirProgram::passes_wide_vector`]); a v4 body passes a
//! 512-bit one in one `zmm` where a v3 body uses two `ymm`
//! ([`HirProgram::passes_avx512_vector`]). A 256-bit vector is a `ymm` at v3 and
//! v4 alike, so a v4 body may call a v3 copy with one.
//!
//! | Copy | Entered from | Signature |
//! |---|---|---|
//! | entry | the switches at the head of its original | carries no wide vector |
//! | inner | other copies only, never a switch | may carry one |
//!
//! A function that hands a wide vector to another body is copied only if that
//! body is copied too, so the call stays within one level. That is a
//! conjunctive greatest fixpoint (`dataflow::conjunctive::Requirements`): a
//! function holds when it can be copied at all and every wide callee it needs
//! holds. Whether a function holds does not depend on the level, so the one
//! fixpoint serves both; what differs is the width that makes a callee needed
//! ([`CalleeWidth`]) and what makes an entry gain. The v3 copies made are the
//! entries that gain and the wide callees they reach (`dataflow::propagate`),
//! so a held function nothing enters costs nothing. The v4 copies are the
//! entries that hold a 512-bit vector and the 512-bit callees they reach: a
//! subset of the v3 copies, which every v4 function keeps beside it.
//!
//! A function that is little more than loops calling an entry is an entry too
//! ([`Selection::with_loop_callers`]): entered once, its copy calls the callee's
//! copy, where the switch and the call into the callee are paid once per call
//! of the loop's function and not once per iteration.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::dataflow;
use axle_sema_kernel::dataflow::conjunctive::Requirements;

use axle_sema_decisions::recording;

use super::body_scan::{BodyScan, CalleeWidth};
use super::copyable::Candidate;
use super::gaining::GainingLoops;
use super::journal::{CopyLevel, CopyRule, CopyVerdict};
use super::outline;

/// The functions to copy for one level, split by how their copy is entered.
#[derive(Debug, Default)]
pub(super) struct TierSelection {
    /// Copied and opened with the switch; their signature carries no wide
    /// vector.
    pub(super) entries: Vec<FunctionId>,
    /// Copied without a switch, called only from other copies of the level.
    pub(super) inner: Vec<FunctionId>,
}

/// What both levels copy. Every function of `v4` is also in `v3`: the original
/// switch tests v4 first and falls through to v3, and a v4 body reaches the v3
/// copy of a callee that takes a 256-bit vector.
#[derive(Debug, Default)]
pub(super) struct Selection {
    /// The `x86-64-v3` copies.
    pub(super) v3: TierSelection,
    /// The `x86-64-v4` copies.
    pub(super) v4: TierSelection,
}

impl TierSelection {
    /// `entries` and the held callees of `width` they reach, ids ascending.
    fn reaching(
        entries: Vec<FunctionId>,
        scans: &[BodyScan<'_>],
        holds: &impl Fn(usize) -> bool,
        width: CalleeWidth,
    ) -> Self {
        let reached = dataflow::propagate(entries.iter().map(|id| id.0), |index| {
            scans
                .get(index as usize)
                .into_iter()
                .flat_map(move |scan| width.callees(scan).iter())
                .map(|callee| callee.0)
                .filter(move |callee| holds(*callee as usize))
        });
        let entry_set: HashSet<FunctionId> = entries.iter().copied().collect();
        let mut inner: Vec<FunctionId> = reached
            .into_iter()
            .map(FunctionId::new)
            .filter(|id| !entry_set.contains(id))
            .collect();
        inner.sort_by_key(|id| id.0);
        Self { entries, inner }
    }
}

impl Selection {
    /// The selection for `program`, ids in ascending order. `gaining` answers
    /// for what a v3 copy executes: a loop the vectoriser rewrites on float
    /// lanes at that level is gain enough for a function that is little more than its
    /// loops. A larger function's loops gain only once `outline` has moved them
    /// out. A v4 copy has no such gain: it is made for a 512-bit vector the
    /// body already holds.
    pub(super) fn of(program: &HirProgram, gaining: &mut GainingLoops) -> Self {
        let scans: Vec<BodyScan> = program
            .functions
            .iter()
            .map(|f| BodyScan::of(f, program))
            .collect();
        let mut requirements = Requirements::over(scans.len());

        for (index, (f, scan)) in program.functions.iter().zip(&scans).enumerate() {
            if !(Candidate { program, f }).is_copyable() || scan.opaque_wide_call {
                requirements.refute(index);
            }

            for callee in &scan.wide_callees {
                requirements.require(index, callee.index());
            }
        }

        let holding = requirements.holding();
        let holds = |index: usize| holding.get(index).copied().unwrap_or(false);

        let enterable = |index: &usize, f: &HirFunction| {
            holds(*index) && (Candidate { program, f }).has_narrow_signature()
        };

        let v3_entries: Vec<FunctionId> = program
            .functions
            .iter()
            .zip(&scans)
            .enumerate()
            .filter(|(index, (f, scan))| {
                enterable(index, f) && (scan.gains_v3(f) || gaining.make_up_most_of(f))
            })
            .map(|(_, (f, _))| f.id)
            .collect();
        let v4_entries: Vec<FunctionId> = program
            .functions
            .iter()
            .zip(&scans)
            .enumerate()
            .filter(|(index, (f, scan))| enterable(index, f) && scan.gains_v4(f))
            .map(|(_, (f, _))| f.id)
            .collect();
        let v3_entries = Self::with_loop_callers(program, &scans, &enterable, v3_entries);
        let v4_entries = Self::with_loop_callers(program, &scans, &enterable, v4_entries);
        let selection = Self {
            v3: TierSelection::reaching(v3_entries, &scans, &holds, CalleeWidth::AboveBaseline),
            v4: TierSelection::reaching(v4_entries, &scans, &holds, CalleeWidth::Avx512),
        };

        if recording() {
            selection.file_verdicts(program, &scans, &holds, gaining);
        }
        selection
    }

    /// `entries` and every function that is little more than loops calling one
    /// of them, to a fixed point: the switch is then paid once per call of the
    /// loop's function and not once per iteration, and the copy calls the
    /// callee's copy, where LLVM can inline it. Ids ascending.
    fn with_loop_callers(
        program: &HirProgram,
        scans: &[BodyScan<'_>],
        enterable: &impl Fn(&usize, &HirFunction) -> bool,
        entries: Vec<FunctionId>,
    ) -> Vec<FunctionId> {
        let mut chosen: HashSet<FunctionId> = entries.into_iter().collect();
        loop {
            let promoted: Vec<FunctionId> = program
                .functions
                .iter()
                .zip(scans)
                .enumerate()
                .filter(|(index, (f, scan))| {
                    !chosen.contains(&f.id)
                        && enterable(index, f)
                        && scan
                            .looped_callees
                            .iter()
                            .any(|callee| chosen.contains(callee))
                        && outline::is_little_more_than_loops_calling(program, f, &chosen)
                })
                .map(|(_, (f, _))| f.id)
                .collect();
            if promoted.is_empty() {
                break;
            }
            chosen.extend(promoted);
        }
        let mut entries: Vec<FunctionId> = chosen.into_iter().collect();
        entries.sort_by_key(|id| id.0);
        entries
    }

    /// One journal line per function holding wide work, and one per function a
    /// copy exists for: the verdict the selection reached and the premise
    /// behind it.
    ///
    /// A function with no wide work and no gaining loop is no candidate and
    /// files nothing, so a question about a vector function is answered and a
    /// scalar program's journal stays free of it.
    fn file_verdicts(
        &self,
        program: &HirProgram,
        scans: &[BodyScan<'_>],
        holds: &impl Fn(usize) -> bool,
        gaining: &mut GainingLoops,
    ) {
        let v3_entries: HashSet<FunctionId> = self.v3.entries.iter().copied().collect();
        let v3_inner: HashSet<FunctionId> = self.v3.inner.iter().copied().collect();
        let v4_entries: HashSet<FunctionId> = self.v4.entries.iter().copied().collect();

        for (index, (f, scan)) in program.functions.iter().zip(scans).enumerate() {
            let evidence = scan.evidence(program, f);
            let v4 = match (v4_entries.contains(&f.id), scan.gains_avx512) {
                (true, _) => Some(CopyVerdict::Copied(CopyRule::Avx512Vectors)),
                (false, true) => Some(CopyVerdict::Refused(scan.refusal_of(
                    program,
                    f,
                    holds(index),
                ))),
                (false, false) => None,
            };
            if let Some(verdict) = v4 {
                verdict.file(f.id, CopyLevel::V4, evidence.clone());
            }

            let verdict = match (v3_entries.contains(&f.id), v3_inner.contains(&f.id)) {
                (true, _) => {
                    let gains_itself = scan.gains_v3(f) || gaining.make_up_most_of(f);
                    CopyVerdict::Copied(match gains_itself {
                        true => scan.rule_of_entry(f),
                        false => CopyRule::CallsACopyInALoop,
                    })
                }
                (false, true) => CopyVerdict::Copied(CopyRule::ReachedByACopy),
                (false, false) => {
                    if !scan.gains && !gaining.make_up_most_of(f) {
                        continue;
                    }
                    CopyVerdict::Refused(scan.refusal_of(program, f, holds(index)))
                }
            };
            let evidence = match verdict {
                CopyVerdict::Copied(CopyRule::ReachedByACopy) => {
                    self.caller_of_an_inner_copy(program, scans, f)
                }
                CopyVerdict::Copied(_) | CopyVerdict::Refused(_) => evidence,
            };
            verdict.file(f.id, CopyLevel::V3, evidence);
        }
    }

    /// The copied function that hands `f` a wide vector, by name: what makes `f`
    /// an inner copy.
    fn caller_of_an_inner_copy(
        &self,
        program: &HirProgram,
        scans: &[BodyScan<'_>],
        f: &HirFunction,
    ) -> String {
        let copied: HashSet<FunctionId> = self
            .v3
            .entries
            .iter()
            .chain(&self.v3.inner)
            .copied()
            .collect();
        let caller = program
            .functions
            .iter()
            .zip(scans)
            .find(|(g, scan)| copied.contains(&g.id) && scan.wide_callees.contains(&f.id))
            .map(|(g, _)| g.name.as_str());
        match caller {
            Some(name) => format!("handed a wide vector by the copied `{name}`"),
            None => "handed a wide vector by a copied function".to_string(),
        }
    }

    /// Whether nothing is copied. Every v4 copy has a v3 sibling, so the v3
    /// half answers for both.
    pub(super) fn is_empty(&self) -> bool {
        self.v3.entries.is_empty() && self.v3.inner.is_empty()
    }
}
