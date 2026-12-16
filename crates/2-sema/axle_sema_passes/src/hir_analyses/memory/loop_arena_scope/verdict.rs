//! The one question both arena readers of a loop ask: does one iteration keep
//! its arena storage to itself?
//!
//! `loop_arena_scope` asks it of the stamped tiers, to decide whether the loop
//! rewinds per iteration. `hir_passes::escape` asks it earlier, of every
//! allocation that may still reach the arena, to decide whether a buffer
//! declared in the body may be bumped there and reclaimed by that rewind. The
//! early reading counts a superset of what the late one counts and every gate
//! is monotone in it, so a body the early reading keeps confined is one the late
//! reading stamps.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::stmt::HirBlock;
use axle_hir::visitor::walk_hir_block;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::checker::Checker;
use super::origin::{collect_body_locals, ArenaOrigins, ArenaStorage};
use super::route::EscapeRoute;

/// What one iteration of a loop does with the arena storage its body bumps.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IterationArena {
    /// The body bumps arena storage, and none of it reaches a place that
    /// outlives the iteration: a rewind may close every turn.
    Confined,
    /// An arena value of the body reaches a place the iteration does not own —
    /// an outer local, a field, a keeping callee, an exit value, a task.
    Escapes,
    /// The body bumps nothing in the arena, so a rewind would reclaim nothing.
    Untouched,
}

impl IterationArena {
    /// Read `body` under `storage`; `outer` holds the locals declared outside it.
    pub(crate) fn of(
        body: &HirBlock,
        outer: &HashSet<LocalId>,
        facts: &OwnershipFacts,
        storage: ArenaStorage,
    ) -> Self {
        Self::read(body, outer, facts, storage).arena
    }

    /// The rule with the evidence it rests on, which the journal files: the
    /// first arena allocation and the first escape.
    pub(super) fn read(
        body: &HirBlock,
        outer: &HashSet<LocalId>,
        facts: &OwnershipFacts,
        storage: ArenaStorage,
    ) -> IterationReading {
        // Arena values are found by ORIGIN, not by the `ArenaRef` type:
        // auto-promotion keeps a `HeapOwned<T>` annotation on a promoted alloc
        // (`escape::arena::promote`), so a type-only gate would miss every
        // promoted value — the use-after-free class this question exists to
        // prevent.
        let origins = ArenaOrigins::of(body, storage);
        let mut body_locals = HashSet::new();
        collect_body_locals(body, &mut body_locals);
        let mut checker = Checker {
            outer_locals: outer,
            body_locals,
            origins: &origins,
            facts,
            first_alloc: None,
            escape: None,
        };
        walk_hir_block(&mut checker, body);
        let arena = match (checker.first_alloc, checker.escape) {
            (_, Some(_)) => IterationArena::Escapes,
            (Some(_), None) => IterationArena::Confined,
            (None, None) => IterationArena::Untouched,
        };
        IterationReading {
            arena,
            first_alloc: checker.first_alloc,
            escape: checker.escape,
        }
    }

    /// `true` when the iteration may rewind to the mark it took at entry.
    pub(crate) fn rewinds(self) -> bool {
        matches!(self, IterationArena::Confined)
    }
}

/// The first escape a walk found, and the expression it was met at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IterationEscape {
    /// How the value left.
    pub(super) route: EscapeRoute,
    /// The expression the route was met at.
    pub(super) at: HirNodeId,
}

/// What one reading of a loop body found: the verdict and the evidence it
/// rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IterationReading {
    /// The verdict.
    pub(super) arena: IterationArena,
    /// The first expression that bumps arena storage, if any does.
    pub(super) first_alloc: Option<HirNodeId>,
    /// The first escape, if the verdict is [`IterationArena::Escapes`].
    pub(super) escape: Option<IterationEscape>,
}
