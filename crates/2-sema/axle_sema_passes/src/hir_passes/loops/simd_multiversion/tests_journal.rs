//! The decision journal of the CPU-level copies: the rule each copy was filed
//! under at each level, and the premise each refusal names.

use axle_hir_core::stamp::Reason;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{Blocker, Decision, Outcome, Subject};

use super::tests::{
    function, journalled, verdict_of, AVX512_LOOP_CALLER, AVX512_SIGNATURE_CHAIN, FACES, RISKY,
    ROW_BODY, WIDE,
};

/// What a `x86-64-v4` line starts with.
const V4_LINE_PREFIX: &str = "x86-64-v4 copy:";

/// Every line filed for the `x86-64-v4` level, by the name of the function it
/// is filed under, so a test holds the whole set and not the lines it expected.
fn v4_lines(program: &HirProgram, log: &[Decision]) -> Vec<(String, Outcome)> {
    let mut lines: Vec<(String, Outcome)> = log
        .iter()
        .filter(|d| d.subject == Subject::CpuLevelCopy && d.detail.starts_with(V4_LINE_PREFIX))
        .filter_map(|d| {
            d.function
                .map(|id| (program.function(id).name.clone(), d.outcome))
        })
        .collect();
    lines.sort_by(|a, b| a.0.cmp(&b.0));
    lines
}

#[test]
fn test_simd_multiversion_journal_copied_function_files_the_rule_it_earned() {
    let (program, log) = journalled(WIDE);
    assert_eq!(
        verdict_of(&program, &log, "scale"),
        Outcome::Applied(Reason::CopyRepaysItsCall)
    );
}

#[test]
fn test_simd_multiversion_journal_loop_free_wide_body_files_the_call_cost() {
    let src = FACES;
    let (program, log) = journalled(src);
    assert_eq!(
        verdict_of(&program, &log, "faces"),
        Outcome::Declined(Blocker::WideWorkBelowTheCallCost)
    );
}

#[test]
fn test_simd_multiversion_journal_throwing_body_files_its_clause() {
    let src = RISKY;
    let (program, log) = journalled(src);
    assert_eq!(
        verdict_of(&program, &log, "risky"),
        Outcome::Declined(Blocker::BodyCannotBeCopied)
    );
    let risky = function(&program, "risky")
        .expect("the fixture defines it")
        .id;
    let line = log
        .iter()
        .find(|d| d.function == Some(risky))
        .expect("the verdict was filed");
    assert!(line.detail.contains("may throw"), "{}", line.detail);
}

/// `drive` breaks no clause of its own: it is refused because the body it
/// hands a wide vector to has no copy, which the line must say apart from a
/// clause of `drive` itself.
#[test]
fn test_simd_multiversion_journal_wide_call_into_an_uncopyable_body_files_the_callee() {
    let src = "
exception Bad {
    constructor(message : string) {
        super(message);
    }
}

fn reduce(a : f32x8, k : i32) : f32 ! Bad {
    if (k < 0) { throw Bad(\"negative\"); }
    let squared : f32x8 = a * a;
    return squared.sum();
}

fn drive(src : f32[]) : f32 {
    var answer : f32 = 0.0;
    for (i of 0..2) {
        let v : f32x8 = f32x8.load(src, i * 8);
        try {
            answer = reduce(v + v, 1);
        } catch e : Bad {
            answer = 1.0;
        }
    }
    return answer;
}

fn main() : i32 {
    let src : f32[] = new f32[16];
    if (drive(src) == 0.0) { return 0; }
    return 1;
}
";
    let (program, log) = journalled(src);
    assert_eq!(
        verdict_of(&program, &log, "drive"),
        Outcome::Declined(Blocker::WideCalleeCannotBeCopied)
    );
}

/// A program with no wide work has no candidate, so the pass files nothing:
/// a scalar program's journal does not fill with refusals nobody asked for.
#[test]
fn test_simd_multiversion_journal_scalar_program_files_nothing() {
    let (_, log) = journalled("fn main() : i32 { return 0; }");
    assert!(log.is_empty(), "{log:?}");
}

/// The journal names the rule: the function is entered once for its loop.
#[test]
fn test_simd_multiversion_journal_loop_calling_an_entry_files_its_rule() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn sweep(src : f32[], mut dst : f32[]) : void {{
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    return 0;
}}
"
    );
    let (program, log) = journalled(&src);
    assert_eq!(
        verdict_of(&program, &log, "sweep"),
        Outcome::Applied(Reason::CopyCallsACopyInALoop)
    );
}

/// An inner copy at `x86-64-v4` is reached by a copy, and says so: the same rule
/// the level below files for it, naming the copy that hands it the vector.
#[test]
fn test_simd_multiversion_journal_v4_inner_copies_file_the_copy_that_reaches_them() {
    let (program, log) = journalled(AVX512_SIGNATURE_CHAIN);
    assert_eq!(
        v4_lines(&program, &log),
        vec![
            (
                "drive".to_string(),
                Outcome::Applied(Reason::CopyHoldsAvx512Vectors)
            ),
            (
                "gives".to_string(),
                Outcome::Applied(Reason::CopyCalledWithAWideVector)
            ),
            (
                "takes".to_string(),
                Outcome::Applied(Reason::CopyCalledWithAWideVector)
            ),
        ]
    );

    let takes = function(&program, "takes")
        .expect("the fixture defines it")
        .id;
    let line = log
        .iter()
        .find(|d| d.function == Some(takes) && d.detail.starts_with(V4_LINE_PREFIX))
        .expect("`takes` is filed at v4");
    assert!(
        line.detail.contains("by the copied `drive`"),
        "{}",
        line.detail
    );
}

/// A function entered at `x86-64-v4` only for the loop that calls a copy holds
/// no 512-bit vector itself: the line says the loop earned it, not the vector.
#[test]
fn test_simd_multiversion_journal_v4_loop_caller_files_the_loop_rule() {
    let (program, log) = journalled(AVX512_LOOP_CALLER);
    assert_eq!(
        v4_lines(&program, &log),
        vec![
            (
                "row".to_string(),
                Outcome::Applied(Reason::CopyHoldsAvx512Vectors)
            ),
            (
                "sweep".to_string(),
                Outcome::Applied(Reason::CopyCallsACopyInALoop)
            ),
        ]
    );
}

/// The step that holds every body to one rounding per operation changes
/// functions that have no copy, so it is filed once against the program, and
/// names the copy that required it.
#[test]
fn test_simd_multiversion_journal_files_the_strict_float_step_against_the_program() {
    let (_, log) = journalled(WIDE);

    let lines: Vec<&Decision> = log
        .iter()
        .filter(|d| d.subject == Subject::FloatContraction)
        .collect();

    assert_eq!(lines.len(), 1, "one program-level line: {lines:?}");
    assert_eq!(lines[0].function, None);
    assert_eq!(
        lines[0].outcome,
        Outcome::Applied(Reason::FusionForbiddenForTheCopies)
    );
    assert!(
        lines[0].detail.contains("`scale`"),
        "the line names the copy that required the step: {}",
        lines[0].detail
    );
}

/// A program no copy was made of keeps its float contract, and says nothing.
#[test]
fn test_simd_multiversion_journal_files_no_strict_float_step_without_a_copy() {
    let (_, log) = journalled("fn main() : i32 { return 0; }\n");

    assert!(
        log.iter().all(|d| d.subject != Subject::FloatContraction),
        "no copy, no float step: {log:?}"
    );
}
