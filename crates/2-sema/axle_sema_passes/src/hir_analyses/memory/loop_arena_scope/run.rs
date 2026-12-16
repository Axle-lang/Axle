//! The pass body: marks each loop whose body's arena allocations are
//! confined to one iteration.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, LocalId};

use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirLoopMeta};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::origin::ArenaStorage;
use super::scopes::{walk_iteration_scopes, IterationScopes};
use super::verdict::IterationArena;

/// Walk every function body and set `meta.arena_per_iteration` on
/// each qualifying loop variant. Idempotent — running the pass twice
/// yields the same flags.
///
/// The ownership facts are built here, from the program as it stands: the
/// rewrites between the escape pass and this one (`drop_insertion` among them)
/// move call sites, and a table built before them describes calls that are gone.
pub(crate) fn compute(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    for f in program.iter_user_functions_mut() {
        let mut stamper = ScopeStamper {
            facts: &facts,
            function: f.id,
        };
        walk_iteration_scopes(&mut f.body, &HashSet::new(), &mut stamper);
    }
}

/// Stamps every loop the descent reaches from the tiers as they are placed, and
/// files what each one concluded.
struct ScopeStamper<'a> {
    facts: &'a OwnershipFacts,
    /// The function whose body is being descended, for the journal's lines.
    function: FunctionId,
}

impl IterationScopes for ScopeStamper<'_> {
    /// Stamp both halves of a loop's arena scope, from one look at one body.
    ///
    /// `arena_per_iteration` says the body's arena allocations are confined to the
    /// iteration, so codegen may rewind at every exit edge.
    /// `arena_finalizers_per_iteration` says that rewind has teardowns to run
    /// first — and it is **implied by** the other, never independent: a body that
    /// is not per-iteration scoped rewinds with its function, whose own watermark
    /// pair covers it. Stamping the pair here, rather than letting two passes each
    /// answer half, is what keeps a rewind from recycling storage whose destructor
    /// has not run.
    fn enter_loop(&mut self, meta: &mut HirLoopMeta, body: &HirBlock, outer: &HashSet<LocalId>) {
        let reading = IterationArena::read(body, outer, self.facts, ArenaStorage::Placed);
        meta.set_arena_per_iteration(reading.arena.rewinds());
        reading.file(self.function);
        meta.set_arena_finalizers_per_iteration(
            meta.arena_per_iteration
                && axle_hir::query::probes::block_registers_arena_finalizer(body),
        );
    }
}
