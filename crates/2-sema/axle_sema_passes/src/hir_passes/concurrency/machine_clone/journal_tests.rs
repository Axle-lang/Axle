//! What the journal says of each function a `spawn` would run: one program per
//! reason, read back from the whole pipeline.

use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use crate::tests::analyze_code;

const COMMON: &str = "class Slow { constructor() {} drop() { sleep(1); } }
struct Point {
    pub x : i32 = 0;
    pub fn slowly(self) : i32 { sleep(1); return self.x; }
}
fn nap(ms : i64) : i32 { sleep(ms); return 1; }
fn holds(k : i32) : i32 { let h : () => i32 = () => k; return nap(1) + k; }
";

/// The clone lines filed while compiling `launched`, spawned as `call`.
fn clone_lines(launched: &str, call: &str) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    analyze_code(&format!(
        "{COMMON}{launched}\nfn main() : i32 {{ return await spawn {call}; }}"
    ))
    .expect("the fixture compiles");
    recording
        .take()
        .into_iter()
        .filter(|decision| decision.subject == Subject::MachineClone)
        .collect()
}

/// The outcome and the words filed for the function `name`.
fn line_of(lines: &[Decision], name: &str) -> (Outcome, String) {
    let line = lines
        .iter()
        .find(|line| line.detail.starts_with(&format!("`{name}` ")))
        .unwrap_or_else(|| panic!("no line for `{name}` among {lines:#?}"));
    (line.outcome, line.detail.clone())
}

#[test]
fn test_journal_a_cloned_function_and_the_ones_it_awaits_are_filed() {
    let lines = clone_lines("fn twice() : i32 { return nap(1) + nap(1); }", "twice()");
    for name in ["twice", "nap"] {
        let (outcome, _) = line_of(&lines, name);
        assert_eq!(outcome, Outcome::Applied(Reason::EveryWaitHasAMachineForm));
    }
}

#[test]
fn test_journal_each_refusal_names_what_keeps_the_stack() {
    for (launched, call, name, blocker, words) in [
        (
            "fn tidies() : i32 { defer nap(1); return 2; }",
            "tidies()",
            "tidies",
            Blocker::WaitWhereAMachineCannotResume,
            "it waits inside a `defer` block",
        ),
        (
            "fn owns() : i32 { let s : Slow = new Slow(); return nap(1); }",
            "owns()",
            "owns",
            Blocker::ReleaseMayWait,
            "it may release an object whose destructor waits",
        ),
        (
            "",
            "holds(3)",
            "holds",
            Blocker::HoldsScopedStorageAcrossAWait,
            "it holds an arena or a closure's environment, which a wait would give back",
        ),
        (
            "fn outer() : i32 { return holds(3); }",
            "outer()",
            "outer",
            Blocker::CallsABodyThatNeedsAStack,
            "it calls `holds`, which keeps one",
        ),
        (
            "fn outer() : i32 { return holds(3); }\nfn outermost() : i32 { return outer(); }",
            "outermost()",
            "outermost",
            Blocker::CallsABodyThatNeedsAStack,
            "it calls `outer`, which keeps one",
        ),
    ] {
        let (outcome, detail) = line_of(&clone_lines(launched, call), name);
        assert_eq!(outcome, Outcome::Declined(blocker), "{detail}");
        assert_eq!(
            detail,
            format!("`{name}` keeps its stack in a `spawn`: {words}")
        );
    }
}

/// Nothing to cut, so nothing to say: a body that never waits, and one no
/// `spawn` runs.
#[test]
fn test_journal_a_function_that_is_no_candidate_files_nothing() {
    let lines = clone_lines("fn adds(a : i32) : i32 { return a + 1; }", "adds(1)");
    assert!(lines.is_empty(), "{lines:#?}");
}
