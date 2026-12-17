//! The decision journal's record of which functions were given a CPU-level copy
//! and, for a function holding wide work, which premise kept it from one.
//!
//! Entry: the selection's verdict for one function. Exit: one journal line
//! filed under the function, so `axle_why fn:<name>` answers "why is this
//! vector function not copied" without reading the selection. A function that
//! holds no wide work is no candidate and files nothing: reporting one for
//! every function in the program would bury the refusals someone asked for.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::body_scan::{BodyScan, CalleeWidth};
use super::candidate::{Selection, TierSelection};
use super::copyable::Uncopyable;
use super::gaining::GainingLoops;
use super::PASS_LABEL;

/// The CPU level a copy is compiled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyLevel {
    /// `x86-64-v3`: 256-bit registers and fused multiply-add.
    V3,
    /// `x86-64-v4`: 512-bit registers.
    V4,
}

impl CopyLevel {
    /// The name of the level as a journal line spells it.
    pub(super) fn label(self) -> &'static str {
        match self {
            CopyLevel::V3 => "x86-64-v3",
            CopyLevel::V4 => "x86-64-v4",
        }
    }
}

/// The rule under which a function was given a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyRule {
    /// The body holds a vector of 256 bits or more and runs enough per call to
    /// repay entering the copy.
    WideVectors,
    /// The body holds an exact `fma`.
    ExactFma,
    /// Loops the vectoriser rewrites on float lanes make up most of the body.
    FloatLoops,
    /// A copied function hands this one a wide vector, so the call stays within
    /// one level only if this one is copied too.
    ReachedByACopy,
    /// The body holds a vector of 512 bits or more.
    Avx512Vectors,
    /// A loop of the body calls a copied function on every iteration: entered
    /// once, its copy calls the callee's copy, where the call can be inlined.
    CallsACopyInALoop,
}

/// The premise that kept a function holding wide work from a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyRefusal {
    /// A loop-free body under the statement floor: the call into the copy costs
    /// more than the wider registers save.
    BelowCallCost,
    /// A clause of [`Candidate::refusal`](super::copyable::Candidate::refusal).
    Uncopyable(Uncopyable),
    /// A wide vector goes into a body no copy can stand for, or into one that
    /// is itself refused.
    WideCalleeUncopyable,
    /// The signature carries a wide vector, so no switch enters the copy, and
    /// no copied function calls it.
    NotEnteredByACopy,
}

/// What the selection concluded for one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyVerdict {
    /// The function is copied, under this rule.
    Copied(CopyRule),
    /// The function holds wide work and is not copied, for this premise.
    Refused(CopyRefusal),
}

impl CopyRule {
    fn reason(self) -> (Reason, &'static str) {
        match self {
            CopyRule::WideVectors => (
                Reason::CopyRepaysItsCall,
                "the body holds a vector of 256 bits or more and runs enough per call to repay the call into its copy",
            ),
            CopyRule::ExactFma => (
                Reason::CopyExecutesFusedMultiplyAdd,
                "an exact `fma` is a call into a CPU-selected kernel at the build's level and an instruction in the copy",
            ),
            CopyRule::FloatLoops => (
                Reason::CopyHoldsFloatLoops,
                "loops the vectoriser rewrites on float lanes make up most of the body",
            ),
            CopyRule::ReachedByACopy => (
                Reason::CopyCalledWithAWideVector,
                "a copied function hands this one a wide vector, so the call stays within one level only if this one is copied too",
            ),
            CopyRule::Avx512Vectors => (
                Reason::CopyHoldsAvx512Vectors,
                "the body holds a 512-bit vector, one register at this level where the level below uses two",
            ),
            CopyRule::CallsACopyInALoop => (
                Reason::CopyCallsACopyInALoop,
                "a loop of the body calls a copied function on every iteration: entered once, its copy calls the callee's copy, where the call can be inlined",
            ),
        }
    }
}

impl CopyRefusal {
    fn blocker(self) -> (Blocker, String) {
        match self {
            CopyRefusal::BelowCallCost => (
                Blocker::WideWorkBelowTheCallCost,
                "the body has no loop and fewer statements than the call into a copy needs to be repaid"
                    .to_string(),
            ),
            CopyRefusal::Uncopyable(clause) => (
                Blocker::BodyCannotBeCopied,
                clause.describe().to_string(),
            ),
            CopyRefusal::WideCalleeUncopyable => (
                Blocker::WideCalleeCannotBeCopied,
                "a wide vector is handed to a body that has no copy, so a copy of this function would cross two levels"
                    .to_string(),
            ),
            CopyRefusal::NotEnteredByACopy => (
                Blocker::NoCopiedCallerEntersIt,
                "the signature carries a wide vector, so no switch enters a copy, and no copied function calls it"
                    .to_string(),
            ),
        }
    }
}

impl CopyVerdict {
    /// File the verdict for the copy of `function` at `level`, with the
    /// `evidence` it rests on.
    pub(super) fn file(self, function: FunctionId, level: CopyLevel, evidence: String) {
        let (outcome, detail) = match self {
            CopyVerdict::Copied(rule) => {
                let (reason, detail) = rule.reason();
                (Outcome::Applied(reason), detail.to_string())
            }
            CopyVerdict::Refused(refusal) => {
                let (blocker, detail) = refusal.blocker();
                (Outcome::Declined(blocker), detail)
            }
        };
        record(move || Decision {
            pass: PASS_LABEL,
            function: Some(function),
            node: None,
            subject: Subject::CpuLevelCopy,
            outcome,
            detail: format!("{} copy: {detail} ({evidence})", level.label()),
        });
    }
}

/// One verdict of a selection, held until the selection is known to be the one
/// installed.
#[derive(Debug, Clone)]
pub(super) struct JournalLine {
    /// The function the verdict is filed under.
    pub(super) function: FunctionId,
    /// The level the verdict is about.
    pub(super) level: CopyLevel,
    /// What the selection concluded.
    pub(super) verdict: CopyVerdict,
    /// What the verdict rests on.
    pub(super) evidence: String,
}

impl JournalLine {
    /// File the line in the decision journal.
    pub(super) fn file(&self) {
        self.verdict
            .file(self.function, self.level, self.evidence.clone());
    }
}

/// The functions one level's selection copied, entries and inner copies apart.
struct TierMembers {
    entries: HashSet<FunctionId>,
    inner: HashSet<FunctionId>,
}

impl TierMembers {
    fn of(tier: &TierSelection) -> Self {
        Self {
            entries: tier.entries.iter().copied().collect(),
            inner: tier.inner.iter().copied().collect(),
        }
    }

    fn is_copied(&self, f: FunctionId) -> bool {
        self.entries.contains(&f) || self.inner.contains(&f)
    }
}

/// The journal of one selection: what it concluded for each function, one line
/// per level.
///
/// Every line is filed under the rule that earned the copy at that level, so a
/// level never borrows the other's reason: a v4 inner copy is reached by a
/// copy, a v4 entry that holds no 512-bit vector is entered for the loop that
/// calls a copy.
pub(super) struct SelectionJournal<'s, 'p, H: Fn(usize) -> bool> {
    /// What was selected.
    pub(super) selection: &'s Selection,
    /// The program the selection was made over.
    pub(super) program: &'p HirProgram,
    /// The scan of each function, by function index.
    pub(super) scans: &'s [BodyScan<'p>],
    /// Whether the function at an index can be copied and everything it hands a
    /// wide vector to can be too.
    pub(super) holds: &'s H,
}

impl<H: Fn(usize) -> bool> SelectionJournal<'_, '_, H> {
    /// One line per function holding wide work, and one per function a copy
    /// exists for, at each level: the verdict the selection reached and the
    /// premise behind it.
    ///
    /// A function with no wide work and no gaining loop is no candidate and
    /// files nothing, so a question about a vector function is answered and a
    /// scalar program's journal stays free of it.
    pub(super) fn lines(&self, gaining: &mut GainingLoops) -> Vec<JournalLine> {
        let v3 = TierMembers::of(&self.selection.v3);
        let v4 = TierMembers::of(&self.selection.v4);
        let mut lines = Vec::new();

        for (index, (f, scan)) in self.program.functions.iter().zip(self.scans).enumerate() {
            let evidence = scan.evidence(self.program, f);

            if let Some(verdict) = self.v4_verdict(index, f, scan, &v4) {
                let cited = evidence.clone();
                let evidence = self.evidence_of(verdict, &v4, CalleeWidth::Avx512, f, cited);
                lines.push(JournalLine {
                    function: f.id,
                    level: CopyLevel::V4,
                    verdict,
                    evidence,
                });
            }
            if let Some(verdict) = self.v3_verdict(index, f, scan, &v3, gaining) {
                let width = CalleeWidth::AboveBaseline;
                let evidence = self.evidence_of(verdict, &v3, width, f, evidence);
                lines.push(JournalLine {
                    function: f.id,
                    level: CopyLevel::V3,
                    verdict,
                    evidence,
                });
            }
        }
        lines
    }

    /// The verdict at `x86-64-v4`: none for a function holding no 512-bit
    /// vector that no copy reaches.
    fn v4_verdict(
        &self,
        index: usize,
        f: &HirFunction,
        scan: &BodyScan<'_>,
        members: &TierMembers,
    ) -> Option<CopyVerdict> {
        match (
            members.entries.contains(&f.id),
            members.inner.contains(&f.id),
        ) {
            (true, _) => Some(CopyVerdict::Copied(match scan.gains_v4(f) {
                true => CopyRule::Avx512Vectors,
                false => CopyRule::CallsACopyInALoop,
            })),
            (false, true) => Some(CopyVerdict::Copied(CopyRule::ReachedByACopy)),
            (false, false) => match scan.gains_avx512 {
                true => Some(CopyVerdict::Refused(scan.refusal_of(
                    self.program,
                    f,
                    (self.holds)(index),
                ))),
                false => None,
            },
        }
    }

    /// The verdict at `x86-64-v3`: none for a function that is no candidate.
    fn v3_verdict(
        &self,
        index: usize,
        f: &HirFunction,
        scan: &BodyScan<'_>,
        members: &TierMembers,
        gaining: &mut GainingLoops,
    ) -> Option<CopyVerdict> {
        match (
            members.entries.contains(&f.id),
            members.inner.contains(&f.id),
        ) {
            (true, _) => {
                let gains_itself = scan.gains_v3(f) || gaining.float_loops_make_up_most_of(f);
                Some(CopyVerdict::Copied(match gains_itself {
                    true => scan.rule_of_entry(f),
                    false => CopyRule::CallsACopyInALoop,
                }))
            }
            (false, true) => Some(CopyVerdict::Copied(CopyRule::ReachedByACopy)),
            (false, false) => match scan.gains || gaining.float_loops_make_up_most_of(f) {
                true => Some(CopyVerdict::Refused(scan.refusal_of(
                    self.program,
                    f,
                    (self.holds)(index),
                ))),
                false => None,
            },
        }
    }

    /// What `verdict` rests on: the body's own evidence, and for an inner copy
    /// the copy that hands it a wide vector.
    fn evidence_of(
        &self,
        verdict: CopyVerdict,
        members: &TierMembers,
        width: CalleeWidth,
        f: &HirFunction,
        body_evidence: String,
    ) -> String {
        match verdict {
            CopyVerdict::Copied(CopyRule::ReachedByACopy) => {
                self.caller_of_an_inner_copy(members, width, f)
            }
            CopyVerdict::Copied(_) | CopyVerdict::Refused(_) => body_evidence,
        }
    }

    /// The copied function that hands `f` a vector of `width`, by name: what
    /// makes `f` an inner copy.
    fn caller_of_an_inner_copy(
        &self,
        members: &TierMembers,
        width: CalleeWidth,
        f: &HirFunction,
    ) -> String {
        let caller = self
            .program
            .functions
            .iter()
            .zip(self.scans)
            .find(|(g, scan)| members.is_copied(g.id) && width.callees(scan).contains(&f.id))
            .map(|(g, _)| g.name.as_str());
        match caller {
            Some(name) => format!("handed a wide vector by the copied `{name}`"),
            None => "handed a wide vector by a copied function".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_decisions::recorder;

    use super::*;
    use crate::hir_passes::loops::simd_multiversion::tests::{
        function, journalled, AVX512_BODY, AVX512_LOOP_CALLER, AVX512_SIGNATURE_CHAIN, WIDE,
    };

    const FUNCTION: FunctionId = FunctionId(7);
    const EVIDENCE: &str = "holds `f32x8`; it loops";

    fn filed(verdict: CopyVerdict) -> Decision {
        let recording = recorder().expect("a fresh thread is not recording");
        verdict.file(FUNCTION, CopyLevel::V3, EVIDENCE.to_string());
        let mut log = recording.take();
        assert_eq!(log.len(), 1, "one verdict, one line");
        log.remove(0)
    }

    #[test]
    fn test_file_copied_verdict_names_the_rule_it_was_copied_under() {
        for (rule, reason) in [
            (CopyRule::WideVectors, Reason::CopyRepaysItsCall),
            (CopyRule::ExactFma, Reason::CopyExecutesFusedMultiplyAdd),
            (CopyRule::FloatLoops, Reason::CopyHoldsFloatLoops),
            (CopyRule::ReachedByACopy, Reason::CopyCalledWithAWideVector),
            (CopyRule::Avx512Vectors, Reason::CopyHoldsAvx512Vectors),
            (CopyRule::CallsACopyInALoop, Reason::CopyCallsACopyInALoop),
        ] {
            let line = filed(CopyVerdict::Copied(rule));
            assert_eq!(line.outcome, Outcome::Applied(reason), "{rule:?}");
            assert_eq!(line.function, Some(FUNCTION));
            assert_eq!(line.subject, Subject::CpuLevelCopy);
        }
    }

    #[test]
    fn test_file_refused_verdict_names_the_missing_premise() {
        for (refusal, blocker) in [
            (
                CopyRefusal::BelowCallCost,
                Blocker::WideWorkBelowTheCallCost,
            ),
            (
                CopyRefusal::Uncopyable(Uncopyable::MayThrow),
                Blocker::BodyCannotBeCopied,
            ),
            (
                CopyRefusal::WideCalleeUncopyable,
                Blocker::WideCalleeCannotBeCopied,
            ),
            (
                CopyRefusal::NotEnteredByACopy,
                Blocker::NoCopiedCallerEntersIt,
            ),
        ] {
            let line = filed(CopyVerdict::Refused(refusal));
            assert_eq!(line.outcome, Outcome::Declined(blocker), "{refusal:?}");
        }
    }

    /// The clause the refusal names is what the reader goes and removes, so it
    /// must reach the line's detail.
    #[test]
    fn test_file_uncopyable_refusal_carries_its_clause_in_the_detail() {
        let line = filed(CopyVerdict::Refused(CopyRefusal::Uncopyable(
            Uncopyable::MayThrow,
        )));
        assert!(line.detail.contains("may throw"), "{}", line.detail);
    }

    /// The two levels file one line each for a function copied at both, so the
    /// level has to be readable on the line.
    #[test]
    fn test_file_detail_names_the_level_of_the_copy() {
        let recording = recorder().expect("a fresh thread is not recording");
        CopyVerdict::Copied(CopyRule::Avx512Vectors).file(
            FUNCTION,
            CopyLevel::V4,
            EVIDENCE.to_string(),
        );
        let log = recording.take();
        assert!(
            log[0].detail.starts_with("x86-64-v4 copy:"),
            "{}",
            log[0].detail
        );
    }

    /// The line cites what the verdict rests on, so a reader does not reopen
    /// the body to learn which vector earned the copy.
    #[test]
    fn test_file_copied_function_cites_its_wide_type_and_its_loop() {
        let (_, log) = journalled(WIDE);
        let line = log
            .iter()
            .find(|d| d.subject == Subject::CpuLevelCopy && d.detail.starts_with("x86-64-v3 copy:"))
            .expect("the copy is filed");
        assert!(line.detail.contains("holds `f32x8`"), "{}", line.detail);
        assert!(line.detail.contains("it loops"), "{}", line.detail);
    }

    /// A function that holds a 512-bit vector and is refused at the v4 level
    /// says so, with the premise: a refusal at one level is not the other's.
    #[test]
    fn test_file_avx512_function_below_the_call_cost_is_refused_at_v4() {
        let src = "
fn mix(src : u32[], mut dst : u32[]) : void {
    let a : u32x16 = u32x16.load(src, 0);
    (a + a).store(dst, 0);
}

fn main() : i32 {
    let src : u32[] = new u32[32];
    var dst : u32[] = new u32[32];
    mix(src, mut dst);
    return dst[0] as i32;
}
";
        let (_, log) = journalled(src);
        let v4: Vec<&Decision> = log
            .iter()
            .filter(|d| {
                d.subject == Subject::CpuLevelCopy && d.detail.starts_with("x86-64-v4 copy:")
            })
            .collect();
        assert_eq!(v4.len(), 1, "{v4:?}");
        assert_eq!(
            v4[0].outcome,
            Outcome::Declined(Blocker::WideWorkBelowTheCallCost)
        );
        assert!(v4[0].detail.contains("no loop"), "{}", v4[0].detail);
    }

    /// An inner copy names the copied function that hands it a wide vector.
    #[test]
    fn test_file_inner_copy_names_the_function_that_hands_it_a_wide_vector() {
        let src = "
fn takes(a : f32x8) : f32 {
    let squared : f32x8 = a * a;
    return squared.sum();
}

fn gives(k : f32) : f32x8 {
    let v : f32x8 = f32x8.splat(k);
    return v * v;
}

fn drive(k : f32) : f32 {
    var total : f32 = 0.0;
    for (i of 0..4) {
        total += takes(gives(k));
    }
    return total;
}

fn main() : i32 {
    if (drive(1.0) == 32.0) { return 0; }
    return 1;
}
";
        let (program, log) = journalled(src);
        let id = function(&program, "takes").expect("fixture").id;
        let line = log
            .iter()
            .find(|d| d.function == Some(id) && d.detail.starts_with("x86-64-v3 copy:"))
            .expect("`takes` is filed");
        assert_eq!(
            line.outcome,
            Outcome::Applied(Reason::CopyCalledWithAWideVector)
        );
        assert!(
            line.detail.contains("by the copied `drive`"),
            "{}",
            line.detail
        );
    }

    /// The journal never says "copied" of a function that has no copy, and
    /// never lets a copy exist that no line accounts for: what is filed and
    /// what is stamped are one set.
    #[test]
    fn test_file_copied_verdicts_and_stamped_copies_are_one_set() {
        for src in [
            WIDE,
            AVX512_BODY,
            AVX512_SIGNATURE_CHAIN,
            AVX512_LOOP_CALLER,
        ] {
            let (program, log) = journalled(src);
            let filed = |level: &str| -> Vec<String> {
                let mut names: Vec<String> = log
                    .iter()
                    .filter(|d| {
                        d.subject == Subject::CpuLevelCopy
                            && matches!(d.outcome, Outcome::Applied(_))
                            && d.detail.starts_with(level)
                    })
                    .filter_map(|d| d.function)
                    .map(|id| program.function(id).name.clone())
                    .collect();
                names.sort();
                names
            };
            let stamped = |copies: &std::collections::HashSet<FunctionId>, suffix: &str| {
                let mut names: Vec<String> = copies
                    .iter()
                    .map(|id| {
                        program
                            .function(*id)
                            .name
                            .trim_end_matches(suffix)
                            .to_string()
                    })
                    .collect();
                names.sort();
                names
            };
            assert_eq!(
                filed("x86-64-v3 copy:"),
                stamped(&program.x86_v3_copies, "$v3")
            );
            assert_eq!(
                filed("x86-64-v4 copy:"),
                stamped(&program.x86_v4_copies, "$v4")
            );
        }
    }
}
