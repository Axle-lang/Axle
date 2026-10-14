//! The relation a bounds-checked access leaves behind it, added to the node
//! that performs the access.
//!
//! An access whose guard emits a trap has, by falling through, shown
//! `0 <= index < length` for the rest of the program. The node's own accesses
//! are proven against its *in*-state, so assuming the relation in the node's
//! assume set only reaches what follows the node — never the access that
//! justifies it.
//!
//! The relation rides the same channel as a branch guard and so dies of the same
//! events: a write to either key retires it through the node-kill and shift
//! transfers of later nodes. Three situations void it before it reaches those
//! transfers, and are refused here:
//!
//! * the node writes either key — the assume set is applied *after* the node's
//!   kills, so it would describe the new value, not the one the guard compared;
//! * the node contains a call — a call forgets field terms after the access ran,
//!   and the assume set would re-assert a relation over them;
//! * the access has no `GuardedPair` (no trap exists, or the index is not the
//!   bare binding).

use std::collections::HashSet;

use axle_sema_kernel::relational::{checked_access_edges, DiffKey};

use super::shape::Mode;
use super::Cfg;
use crate::hir_analyses::relational::graph::record::PendingRec;

impl Cfg<'_> {
    /// Add the relation each guarded access of the payload being described
    /// leaves behind it (Build only).
    pub(super) fn assume_established_bounds(&mut self) {
        if !matches!(self.mode, Mode::Build) || self.cur.has_call || self.cur.cs_barrier {
            return;
        }
        let rewritten: HashSet<u32> = self
            .cur
            .writes
            .iter()
            .flat_map(|&written| self.keys.kill_keys(written))
            .collect();
        let edges: Vec<_> = self
            .cur
            .accesses
            .iter()
            .filter_map(PendingRec::established)
            .filter(|pair| !rewritten.contains(&pair.index) && !rewritten.contains(&pair.length))
            .flat_map(|pair| checked_access_edges(DiffKey::new(pair.index, pair.length)))
            .collect();
        self.cur.assume.extend(edges);
    }
}
