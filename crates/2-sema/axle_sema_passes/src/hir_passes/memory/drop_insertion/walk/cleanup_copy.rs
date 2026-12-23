//! One copy of a deferred body or of a `finally`, walked where it runs.
//!
//! Such code runs at every exit that crosses it, and what it owes differs at
//! each: what it raises, or its own `return`, releases what that exit has not
//! released yet. So it is walked once per exit, with the frames taken out to
//! where it runs, by the walk every other block gets: its own bindings are
//! released, and its raising sites carry their cleanups.
//!
//! Entry: the untouched source of the cleanup. Exit: a walked copy with fresh
//! node ids, the cleanups of its raising sites filed under those ids.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::LocalId;

use axle_hir::build;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::HirStmtRewrite;

use axle_sema_ownership::exits::ExitFrames;
use axle_sema_ownership::ledger::ReleaseLedger;

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::bindings::departing::DepartureWatch;
use crate::hir_passes::memory::drop_insertion::bindings::hand_release::HandRelease;
use crate::hir_passes::memory::drop_insertion::decision::table::SiteDecisions;
use crate::hir_passes::memory::drop_insertion::fields::written_fields::WrittenFields;
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan, Withheld};
use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

/// What the walk knows at one statement, kept while the user code of an exit
/// taken there is walked.
pub(super) struct WalkPoint {
    exits: ExitFrames<CleanupEntry, TryFrame>,
    releases: ReleaseLedger<Backed, ReleasePlan, Withheld>,
    hand_released: HashMap<LocalId, HandRelease>,
    awaiting_store_release: HashSet<LocalId>,
    departure_watch: DepartureWatch,
    written_fields: WrittenFields,
    decisions: SiteDecisions,
}

impl Walker<'_> {
    /// What the walk knows here. The decisions start empty for the code walked
    /// next: a copy decides its sites again, and each copy is asked alone.
    pub(super) fn walk_point(&mut self) -> WalkPoint {
        WalkPoint {
            exits: self.exits.clone(),
            releases: self.releases.clone(),
            hand_released: self.hand_released.clone(),
            awaiting_store_release: self.awaiting_store_release.clone(),
            departure_watch: self.departure_watch.clone(),
            written_fields: self.written_fields.clone(),
            decisions: mem::take(&mut self.decisions),
        }
    }

    /// Go on from `point`, as if the code walked since had not been: it runs on
    /// a path of its own. What it decided is kept for the sites only a copy
    /// reaches.
    pub(super) fn resume_at(&mut self, point: WalkPoint) {
        let of_copies = mem::replace(&mut self.decisions, point.decisions);
        self.decisions_of_copies.adopt_missing(of_copies);
        self.exits = point.exits;
        self.releases = point.releases;
        self.hand_released = point.hand_released;
        self.awaiting_store_release = point.awaiting_store_release;
        self.departure_watch = point.departure_watch;
        self.written_fields = point.written_fields;
    }

    /// `source` walked as it runs here, a statement block of its own.
    ///
    /// `passed_over` is what the exit left alive on its way: the copy owes it
    /// where it raises or leaves by itself, and never where it runs to its end.
    ///
    /// The walk reads `source` under its own node ids, which the facts of the
    /// body are keyed by; the ids are renewed afterwards, and the cleanups filed
    /// for its raising sites follow them.
    pub(super) fn cleanup_copy(
        &mut self,
        source: HirBlock,
        passed_over: &[CleanupEntry],
    ) -> HirBlock {
        let ruled_out = self.ruled_out.clone();
        if self.exits.open().is_err() {
            self.report_drift();
        }
        for entry in passed_over {
            if self.exits.register(entry.clone()).is_err() {
                self.report_drift();
            }
        }
        let mut copy = source;
        self.rewrite_block(&mut copy);
        if self.exits.close().is_err() {
            self.report_drift();
        }
        self.renew_node_ids(&mut copy);
        self.ruled_out = ruled_out;
        copy
    }

    fn renew_node_ids(&mut self, copy: &mut HirBlock) {
        for (walked, renewed) in build::refresh_block_ids_mapped(copy, self.ids) {
            if let Some(cleanups) = self.unwind_stamps.remove(&walked) {
                self.unwind_stamps.insert(renewed, cleanups);
            }
        }
    }
}
