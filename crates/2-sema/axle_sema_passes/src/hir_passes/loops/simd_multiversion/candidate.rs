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

use axle_sema_decisions::recording;
use axle_sema_kernel::dataflow;
use axle_sema_kernel::dataflow::conjunctive::Requirements;

use super::body_scan::{BodyScan, CalleeWidth};
use super::copyable::Candidate;
use super::gaining::GainingLoops;
use super::journal::{JournalLine, SelectionJournal};
use super::outline::HotLoops;

/// The functions to copy for one level, split by how their copy is entered.
#[derive(Debug, Default)]
pub(super) struct TierSelection {
    /// Copied and opened with the switch; their signature carries no wide
    /// vector.
    pub(super) entries: Vec<FunctionId>,
    /// Copied without a switch, called only from other copies of the level.
    pub(super) inner: Vec<FunctionId>,
}

impl TierSelection {
    /// The lowest-id function this level enters, `None` when it enters none.
    /// An inner copy is reached only from an entry, so a level with no entry
    /// has no copy at all.
    pub(super) fn first_entry(&self) -> Option<FunctionId> {
        self.entries.iter().copied().min()
    }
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
    /// The journal lines this selection earns, filed by
    /// [`Selection::file_journal`] when it is the installed one. Empty unless a
    /// recording is open.
    journal: Vec<JournalLine>,
}

impl TierSelection {
    /// Whether nothing is copied at this level.
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.inner.is_empty()
    }

    /// Whether `function` is copied at this level, as an entry or an inner copy.
    pub(super) fn copies(&self, function: FunctionId) -> bool {
        self.entries.contains(&function) || self.inner.contains(&function)
    }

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
                enterable(index, f) && (scan.gains_v3(f) || gaining.float_loops_make_up_most_of(f))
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
        let mut v4_entries = Self::with_loop_callers(program, &scans, &enterable, v4_entries);
        // `install_copies` walks the v3 entries to open the switches, so a v4
        // entry no v3 entry names would be a copy nothing reaches.
        v4_entries.retain(|id| v3_entries.contains(id));
        let v3 = TierSelection::reaching(v3_entries, &scans, &holds, CalleeWidth::AboveBaseline);
        let mut v4 = TierSelection::reaching(v4_entries, &scans, &holds, CalleeWidth::Avx512);
        v4.inner.retain(|id| v3.copies(*id));
        let mut selection = Self {
            v3,
            v4,
            journal: Vec::new(),
        };

        if recording() {
            let journal = SelectionJournal {
                selection: &selection,
                program,
                scans: &scans,
                holds: &holds,
            };
            selection.journal = journal.lines(gaining);
        }
        selection
    }

    /// File the journal of this selection, once it is the one installed. A
    /// selection made and then replaced files nothing: two lines under one
    /// function would answer a question with the verdict of a selection that
    /// never ran.
    pub(super) fn file_journal(&self) {
        for line in &self.journal {
            line.file();
        }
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
                        && HotLoops::wide_or_entering_loops_make_up_most_of(program, f, &chosen)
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

    /// Whether nothing is copied at either level. `of` keeps every v4 copy
    /// within the v3 set, so the v3 half would answer for both; both are asked
    /// so the answer does not rest on that.
    pub(super) fn is_empty(&self) -> bool {
        self.v3.is_empty() && self.v4.is_empty()
    }
}
