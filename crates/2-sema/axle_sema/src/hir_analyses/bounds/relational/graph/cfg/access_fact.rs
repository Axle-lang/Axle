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
//! * the node carries a barrier — a field barrier or any call — which may rewrite
//!   a key an edge names after the access ran, so the assume set would re-assert a
//!   relation over the rewrite. Asked once of the node, dropping the whole set;
//! * the node writes either key — the assume set is applied *after* the node's
//!   kills, so it would describe the new value, not the one the guard compared.
//!   Asked per pair, so an access whose keys outlived the node's writes keeps its
//!   edges;
//! * the access has no `GuardedPair` — no trap was emitted, or the index is not the
//!   bare binding — and leaves no relation to add.

use std::collections::HashSet;

use super::Cfg;
use crate::hir_analyses::relational::graph::record::PendingRec;

impl Cfg<'_> {
    /// Add the relation each guarded access of the payload being described
    /// leaves behind it (Build only).
    pub(super) fn assume_established_bounds(&mut self) {
        if !self.mode.is_build() || self.cur.may_rewrite_tracked_keys() {
            return;
        }
        let rewritten_keys = self.rewritten_keys();
        let edges = self
            .cur
            .accesses
            .iter()
            .filter_map(PendingRec::established)
            .flat_map(|pair| pair.surviving_edges(&rewritten_keys));
        self.cur.assume.extend(edges);
    }

    /// The interned keys this node's writes kill.
    fn rewritten_keys(&self) -> HashSet<u32> {
        self.cur
            .writes
            .iter()
            .flat_map(|&written| self.keys.kill_keys(written))
            .collect()
    }
}
