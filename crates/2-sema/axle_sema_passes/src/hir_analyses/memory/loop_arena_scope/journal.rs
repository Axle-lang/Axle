//! The decision-journal record of each loop `loop_arena_scope` brackets or
//! refuses to.
//!
//! Entry: the [`IterationReading`] of one loop body. Exit: one line saying that
//! the body's arena storage is confined to the iteration, or naming the route by
//! which the first arena value left it. A body that bumps nothing in the arena
//! has no rewind to decide, and files nothing.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::route::IterationReading;
use super::verdict::IterationArena;

const PASS: &str = "loop_arena_scope";

impl IterationReading {
    /// File this reading for the loop in `function`.
    pub(super) fn file(self, function: FunctionId) {
        match self.arena {
            IterationArena::Untouched => {}
            IterationArena::Confined | IterationArena::Escapes => {
                record(|| self.decision(function));
            }
        }
    }

    fn decision(self, function: FunctionId) -> Decision {
        let (outcome, node, detail) = match self.escape {
            Some(escape) => (
                Outcome::Declined(Blocker::ArenaValueOutlivesIteration),
                Some(escape.at),
                format!(
                    "an arena value outlives the iteration: {}",
                    escape.route.words()
                ),
            ),
            None => (
                Outcome::Applied(Reason::ArenaStorageConfinedToIteration),
                self.first_alloc,
                "no arena value the body bumps reaches a place the iteration does not own, so every turn may rewind to the mark it took"
                    .to_string(),
            ),
        };
        Decision {
            pass: PASS,
            function: Some(function),
            node,
            subject: Subject::IterationRewind,
            outcome,
            detail,
        }
    }
}
