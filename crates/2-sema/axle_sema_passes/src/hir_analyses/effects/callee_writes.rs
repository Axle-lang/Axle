//! Per-function write summary — stamps `HirFunction::writes_when_called` from
//! the one derivation, `axle_sema_facts::call::writes::summarise`.
//!
//! Two rows, one writer module, the shape `may_throw` / `may_throw_post_fault`
//! take:
//!
//! | Row | Trait calls | Read by |
//! |---|---|---|
//! | `callee_writes` ([`before_dispatch`]) | unknown: the dispatch rows are not whole yet | the relational field barrier, `call_effects_post_fault` |
//! | `callee_writes_final` ([`after_dispatch`]) | every body its rows can run | `loop_bounds_hoist` |
//!
//! Entry: `purity`, `nofree` and `arena_usage` have run (the summary is floored
//! by the first two and tainted by the third), and `template_body` has cleared
//! the instances. Exit: every function's summary overwritten. A call graph that
//! cannot be built leaves every function at `Anything`, which is what an
//! unstamped function already reads, and files the refusal in the decision
//! journal so the conservative answer is not mistaken for a pass that never ran.

use axle_hir_core::verdict::CalleeWrites;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{Blocker, Decision, Outcome, Subject};
use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_facts::call::writes;

use axle_sema_kernel::graph::cfg::CfgError;

/// The schedule label of the row that reads trait calls as unknown callees.
const BEFORE_DISPATCH: &str = "callee_writes";
/// The schedule label of the row that follows trait calls into their bodies.
const AFTER_DISPATCH: &str = "callee_writes_final";

/// Row `callee_writes`: a trait call is read as an unknown callee, because
/// `trait_box_synth` has not completed the dispatch rows yet.
pub(crate) fn before_dispatch(program: &mut HirProgram) {
    stamp(program, TraitPolicy::Opaque, BEFORE_DISPATCH);
}

/// Row `callee_writes_final`: a trait call is followed into every body its
/// rows can run, class rows and coercion boxes alike.
pub(crate) fn after_dispatch(program: &mut HirProgram) {
    let rows = TraitRows::of(program);
    stamp(program, TraitPolicy::Expand(&rows), AFTER_DISPATCH);
}

fn stamp(program: &mut HirProgram, traits: TraitPolicy<'_>, pass: &'static str) {
    let summaries = summaries_or_refusal(writes::summarise(program, traits), pass);
    for (position, function) in program.functions.iter_mut().enumerate() {
        let summary = summaries
            .get(position)
            .cloned()
            .unwrap_or(CalleeWrites::Anything);
        function.set_writes_when_called(summary);
    }
}

/// The summaries, or none when the call graph would not build: every function is
/// then read as writing anything, the answer that keeps every fact a call may
/// end, and the refusal is filed so a reader can tell it from an unrun pass.
fn summaries_or_refusal(
    summaries: Result<Vec<CalleeWrites>, CfgError>,
    pass: &'static str,
) -> Vec<CalleeWrites> {
    match summaries {
        Ok(summaries) => summaries,
        Err(refusal) => {
            axle_sema_decisions::record(|| Decision {
                pass,
                function: None,
                node: None,
                subject: Subject::CalleeWrites,
                outcome: Outcome::Declined(Blocker::CallGraphNotBuilt),
                detail: refusal.to_string(),
            });
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refused call graph leaves every function at the conservative answer and
    /// says so in the journal, under the row that refused.
    #[test]
    fn test_callee_writes_refused_graph_is_journalled_and_summarises_nothing() {
        const PUSHED_NODES: usize = 1;
        let recorder = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        let refusal = CfgError::EdgeNodeOutOfRange {
            node: PUSHED_NODES,
            node_count: PUSHED_NODES,
        };
        assert!(summaries_or_refusal(Err(refusal), BEFORE_DISPATCH).is_empty());
        let log = recorder.take();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].pass, BEFORE_DISPATCH);
        assert_eq!(log[0].subject, Subject::CalleeWrites);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::CallGraphNotBuilt)
        );
    }

    /// A graph that builds files nothing: the journal holds refusals, and the
    /// summaries are the answer.
    #[test]
    fn test_callee_writes_built_graph_files_nothing() {
        let recorder = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        let summaries = vec![CalleeWrites::Anything];
        assert_eq!(summaries_or_refusal(Ok(summaries), AFTER_DISPATCH).len(), 1);
        assert!(recorder.take().is_empty());
    }
}
