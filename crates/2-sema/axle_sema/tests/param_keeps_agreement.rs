//! One property: **what a parameter states is never less than what its body does.**
//!
//! `param_keeps` states what each function keeps of its arguments before the passes that
//! rewrite bodies, and every later pass believes it. A rewrite that made a body keep more
//! than it states would have a caller release an object the callee still holds. So each
//! `compile_pass` sample is run to the end of sema, its stamps are withdrawn, and the
//! bodies are read again.
//!
//! The other direction is not asked here: the last passes write releases and cut coroutines,
//! so a body read at the end of sema says less than it did for its callers.

mod support;

use axle_hir::program::HirProgram;

use axle_sema::{analyze_recovering, AnalyzeOptions};
use axle_sema_facts::ownership::param::keep::Keep;
use axle_sema_facts::ownership::retention::OwnershipFacts;

/// Fewer kept parameters than this means the corpus no longer asks the question.
const KEPT_PARAMETERS_THE_CORPUS_MUST_HOLD: usize = 500;

/// What the statements of one program say, against its bodies.
#[derive(Default)]
struct Agreement {
    /// The parameters a body keeps though it is stated to let them go.
    understated: Vec<String>,
    /// How many parameters are stated to be kept.
    kept: usize,
}

/// Read the bodies of `program` again and compare.
///
/// A parameter stated [`Keep::Unfollowed`] is not proven let go, so it promises nothing.
fn agreement_of(program: &HirProgram) -> Agreement {
    let mut unstated = program.clone();
    let params = unstated.functions.iter_mut().flat_map(|f| &mut f.params);
    params.for_each(|param| param.withdraw_body_keep());
    let stated = OwnershipFacts::build(program);
    let read = OwnershipFacts::build(&unstated);

    let mut agreement = Agreement::default();
    let with_a_body = program.functions.iter().filter(|f| f.holds_a_body());
    for function in with_a_body {
        for index in 0..function.params.len() {
            let says: Keep = stated.body_keep_of_param(function.id, index);
            let does: Keep = read.body_keep_of_param(function.id, index);
            agreement.kept += usize::from(says.retains());
            if does.retains() && says == Keep::Nothing {
                agreement.understated.push(format!(
                    "parameter {index} of `{}`: states {says:?}, keeps {does:?}",
                    function.name
                ));
            }
        }
    }
    agreement
}

#[test]
fn test_corpus_no_body_keeps_more_than_its_parameters_state() {
    let meta = support::stdlib_metadata();
    let mut all_kept = 0;
    let mut disagreements = Vec::new();
    for (relative, path) in support::collect_samples() {
        if support::expect_pass(&relative) != Some(true) {
            continue;
        }
        let parsed = support::parsed_pass_sample(&relative, &path);
        let (program, _) = analyze_recovering(&parsed, AnalyzeOptions::with_stdlib(&meta));
        let agreement = agreement_of(&program);
        all_kept += agreement.kept;
        let named = agreement
            .understated
            .into_iter()
            .map(|line| format!("{relative}: {line}"));
        disagreements.extend(named);
    }
    assert!(disagreements.is_empty(), "{}", disagreements.join("\n"));
    assert!(
        all_kept >= KEPT_PARAMETERS_THE_CORPUS_MUST_HOLD,
        "only {all_kept} kept parameters reached: the agreement is vacuous"
    );
}
