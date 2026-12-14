//! The decision journal's record of which functions were given a CPU-level copy
//! and, for a function holding wide work, which premise kept it from one.
//!
//! Entry: the selection's verdict for one function. Exit: one journal line
//! filed under the function, so `axle_why fn:<name>` answers "why is this
//! vector function not copied" without reading the selection. A function that
//! holds no wide work is no candidate and files nothing: reporting one for
//! every function in the program would bury the refusals someone asked for.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::copyable::Uncopyable;

/// The CPU level a copy is compiled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyLevel {
    /// `x86-64-v3`: 256-bit registers and fused multiply-add.
    V3,
    /// `x86-64-v4`: 512-bit registers.
    V4,
}

impl CopyLevel {
    fn label(self) -> &'static str {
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
    /// File the verdict for the copy of `function` at `level`.
    pub(super) fn file(self, function: FunctionId, level: CopyLevel) {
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
            pass: "simd_multiversion",
            function: Some(function),
            node: None,
            subject: Subject::CpuLevelCopy,
            outcome,
            detail: format!("{} copy: {detail}", level.label()),
        });
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_decisions::recorder;

    use super::*;

    const FUNCTION: FunctionId = FunctionId(7);

    fn filed(verdict: CopyVerdict) -> Decision {
        let recording = recorder().expect("a fresh thread is not recording");
        verdict.file(FUNCTION, CopyLevel::V3);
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
        CopyVerdict::Copied(CopyRule::Avx512Vectors).file(FUNCTION, CopyLevel::V4);
        let log = recording.take();
        assert!(
            log[0].detail.starts_with("x86-64-v4 copy:"),
            "{}",
            log[0].detail
        );
    }
}
