//! What the pass tells a reader about a function it did not rewrite.
//!
//! Only a function that **calls itself** is filed. Every other function in the
//! program would otherwise report a refusal, and the answer to "why is my
//! recursion not a loop" would arrive buried under every function that never
//! asked the question.

use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::HirFunction;
use axle_hir::query::control_flow::TailExpression;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::eligibility::is_tre_shadowable;

/// File this function's tail-recursion verdict.
pub(super) fn verdict(f: &HirFunction, outcome: Outcome, detail: String) {
    let (id, name) = (f.id, f.name.clone());
    record(move || Decision {
        pass: "self_tail_call",
        function: Some(id),
        node: None,
        subject: Subject::TailCall,
        outcome,
        detail: format!("`{name}`: {detail}"),
    });
}

/// Why this function was left alone, when it calls itself and was not rewritten.
///
/// Each arm names the premise the rewrite needed, in the order
/// [`super::eligibility::is_eligible`] checks them, so the answer is the *first*
/// thing that would have to change rather than a list of everything wrong at
/// once.
pub(super) fn refusal(f: &HirFunction) -> (Blocker, String) {
    if f.is_async {
        return (
            Blocker::BodyNotAnalysable,
            "an async body suspends, so its frame outlives the call".to_string(),
        );
    }
    if !matches!(
        f.kind,
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. }
    ) {
        return (
            Blocker::BodyNotAnalysable,
            "only a free or static function is rewritten; a receiver is not a shadowable parameter"
                .to_string(),
        );
    }
    if let Some(p) = f.params.iter().find(|p| !is_tre_shadowable(p)) {
        return (
            Blocker::ParameterOwnsItsArgument,
            format!("parameter `{}` takes ownership of its argument", p.name),
        );
    }
    if !f.body.terminates(TailExpression::Exits) {
        return (
            Blocker::NotEveryPathReturns,
            "a path out of the body falls through, and a `while(true)` is left only by a `return`"
                .to_string(),
        );
    }
    (
        Blocker::RecursionNotInTailPosition,
        "the self-call is not the whole of what the function returns".to_string(),
    )
}
