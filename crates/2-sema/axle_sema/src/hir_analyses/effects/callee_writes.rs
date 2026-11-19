//! Per-function write summary — stamps `HirFunction::writes_when_called` from
//! the one derivation, `axle_hir_facts::call::writes::summarise`.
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
//! unstamped function already reads.

use axle_hir::{CalleeWrites, HirProgram};

use axle_hir_facts::call::from_hir::TraitPolicy;
use axle_hir_facts::call::trait_rows::TraitRows;
use axle_hir_facts::call::writes;

/// Row `callee_writes`: a trait call is read as an unknown callee, because
/// `trait_box_synth` has not completed the dispatch rows yet.
pub(crate) fn before_dispatch(program: &mut HirProgram) {
    stamp(program, TraitPolicy::Opaque);
}

/// Row `callee_writes_final`: a trait call is followed into every body its
/// rows can run, class rows and coercion boxes alike.
pub(crate) fn after_dispatch(program: &mut HirProgram) {
    let rows = TraitRows::of(program);
    stamp(program, TraitPolicy::Expand(&rows));
}

fn stamp(program: &mut HirProgram, traits: TraitPolicy<'_>) {
    // A graph that would not build summarises nothing: every function is then
    // read as writing anything, the answer that keeps every fact a call may end.
    let summaries = match writes::summarise(program, traits) {
        Ok(summaries) => summaries,
        Err(_unbuildable) => Vec::new(),
    };
    for (node, function) in program.functions.iter_mut().enumerate() {
        let summary = summaries
            .get(node)
            .cloned()
            .unwrap_or(CalleeWrites::Anything);
        function.set_writes_when_called(summary);
    }
}
