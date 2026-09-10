//! Node-id minting on [`HirProgram`] — the one path by which a
//! [`HirNodeId`] comes into existence.
//!
//! Sema's `LowerCtx` mints during AST→HIR conversion and publishes its mark
//! here with [`HirProgram::set_node_id_watermark`]; Phase-2 passes that
//! introduce nodes afterwards mint on top of it, either one at a time
//! ([`HirProgram::alloc_node_id`]) or through a detached
//! [`NodeIdAllocator`] when the borrow checker forbids a second `&mut self`.
//!
//! Two properties hold across all of them, and both are load-bearing for the
//! `HirNodeId`-keyed tables on [`HirProgram`]:
//!
//! * ids are strictly increasing and never re-issued, so a fact stamped
//!   against a node stays that node's;
//! * [`HirNodeId::SYNTHETIC`] is never handed out, so a node built outside
//!   lowering cannot land on a lowered node's key.

use axle_common::id_alloc::IdAllocator;

use super::HirProgram;
use crate::ids::HirNodeId;

/// Detachable minter of fresh [`HirNodeId`]s for Phase-2 passes that
/// introduce nodes after AST→HIR lowering (inline, refcount-inc / drop
/// insertion, loop rewriting) — the generic
/// [`axle_common::id_alloc::IdAllocator`] specialised to [`HirNodeId`].
/// Obtained from [`HirProgram::take_node_id_allocator`] and handed back
/// with [`HirProgram::restore_node_id_allocator`]. `fresh` is the only
/// place the high-water mark advances, so the increment cannot be
/// forgotten — the failure mode of the open-coded `*cursor += 1` pattern
/// (a dropped bump silently re-issues an id, colliding two distinct nodes).
pub type NodeIdAllocator = IdAllocator<HirNodeId>;

/// The program's [`HirNodeId`] high-water mark. A newtype for exactly one
/// reason: its `Default` is [`HirNodeId::FIRST`], not the `u32` zero. Zero is
/// [`HirNodeId::SYNTHETIC`], reserved for nodes no minter issued; a program
/// whose counter defaulted there would hand that id to a real node and alias
/// it with every synthetic one.
#[derive(Debug, Clone, Copy)]
pub(super) struct NodeIdWatermark(u32);

impl Default for NodeIdWatermark {
    fn default() -> Self {
        Self(HirNodeId::FIRST.0)
    }
}

impl HirProgram {
    /// Mint a fresh [`HirNodeId`] using the program's high-water mark. Used
    /// by Phase 2 passes that introduce new nodes after AST→HIR lowering —
    /// most notably `inline_trivial`, which re-allocates ids for cloned
    /// trivial-fn subtrees so the program-wide unique-node-id invariant holds
    /// across inlining.
    pub fn alloc_node_id(&mut self) -> HirNodeId {
        // Mint through the shared allocator so its checked `fresh()` is the
        // ONE place the watermark advances. An open-coded `+= 1` would be a
        // second, *unchecked* mint path into the very id space `IdAllocator`
        // owns — it would silently wrap at `u32::MAX` and alias two nodes,
        // the exact failure `fresh`'s `checked_add` guards against.
        let mut alloc = self.take_node_id_allocator();
        let id = alloc.fresh();
        self.restore_node_id_allocator(alloc);
        id
    }

    /// The next [`HirNodeId`] value the program would hand out — its
    /// high-water mark. Read-only: a pass that needs to mint takes an
    /// allocator instead, so the mark advances through one checked path.
    ///
    /// Never below [`HirNodeId::FIRST`], so a caller seeding its own
    /// allocator from it cannot re-open [`HirNodeId::SYNTHETIC`].
    pub fn node_id_watermark(&self) -> u32 {
        self.node_ids.0
    }

    /// Publish `next` as the program's high-water mark — the write-back a
    /// producer that mints on its own allocator (sema's `LowerCtx` during
    /// AST→HIR lowering) performs when its session ends.
    ///
    /// Floored at [`HirNodeId::FIRST`]: a republished mark of `0` would let
    /// the next mint hand out [`HirNodeId::SYNTHETIC`] to a live node, and
    /// every table keyed by that id would then serve its fact to the
    /// placeholder nodes that share the sentinel.
    pub fn set_node_id_watermark(&mut self, next: u32) {
        self.node_ids = NodeIdWatermark(next.max(HirNodeId::FIRST.0));
    }

    /// Detach a [`NodeIdAllocator`] seeded at the program's current
    /// high-water mark. A Phase-2 pass that mints nodes while holding
    /// `&mut self.functions` cannot call [`Self::alloc_node_id`]
    /// (it would need a second `&mut self`); it takes the allocator,
    /// threads it through its walk, then hands it back via
    /// [`Self::restore_node_id_allocator`]. The allocator's `fresh`
    /// is the single mint point, so the `+= 1` can never be dropped.
    ///
    /// While the allocator is held, the program's own mark is stale — the
    /// caller must not also call [`Self::alloc_node_id`] until it is
    /// restored. The borrow checker enforces this for the usual caller
    /// (which holds `&mut self.functions` across the walk, blocking any
    /// concurrent `&mut self`).
    pub fn take_node_id_allocator(&mut self) -> NodeIdAllocator {
        NodeIdAllocator::new(self.node_id_watermark())
    }

    /// Re-attach an allocator detached by [`Self::take_node_id_allocator`],
    /// writing its high-water mark back onto the program.
    pub fn restore_node_id_allocator(&mut self, alloc: NodeIdAllocator) {
        self.set_node_id_watermark(alloc.high_water());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_node_id_allocator_fresh_advances_high_water() {
        let mut a = NodeIdAllocator::new(HirNodeId::FIRST.0);
        assert_eq!(a.high_water(), 1);
        let first = a.fresh();
        let second = a.fresh();
        assert_eq!(first, HirNodeId::FIRST);
        assert_eq!(second, HirNodeId::new(2));
        assert_ne!(first, second, "every mint is unique");
        assert_eq!(a.high_water(), 3, "high-water tracks the count minted");
    }

    #[test]
    fn test_node_id_allocator_seeds_at_given_mark() {
        let mut a = NodeIdAllocator::new(42);
        assert_eq!(a.high_water(), 42);
        assert_eq!(a.fresh(), HirNodeId::new(42));
        assert_eq!(a.high_water(), 43);
    }

    /// The sentinel is outside the mintable space: a run of mints off a
    /// fresh program never produces it, and the first one lands on
    /// [`HirNodeId::FIRST`].
    #[test]
    fn test_alloc_node_id_never_mints_the_synthetic_sentinel() {
        let mut p = HirProgram::new();
        assert_eq!(
            p.node_id_watermark(),
            HirNodeId::FIRST.0,
            "a fresh program starts above the reserved sentinel"
        );
        let minted: Vec<HirNodeId> = (0..8).map(|_| p.alloc_node_id()).collect();
        assert_eq!(minted[0], HirNodeId::FIRST);
        assert!(
            !minted.contains(&HirNodeId::SYNTHETIC),
            "id 0 is reserved for nodes built outside lowering"
        );
    }

    #[test]
    fn test_take_node_id_allocator_seeds_above_the_sentinel() {
        let mut p = HirProgram::new();
        let mut alloc = p.take_node_id_allocator();
        assert_eq!(alloc.fresh(), HirNodeId::FIRST);
    }

    /// A producer republishing a stale zero mark must not re-open the
    /// sentinel; a real mark is honoured verbatim.
    #[test]
    fn test_set_node_id_watermark_floors_at_first_and_honours_a_real_mark() {
        let mut p = HirProgram::new();
        p.set_node_id_watermark(0);
        assert_eq!(p.alloc_node_id(), HirNodeId::FIRST);
        p.set_node_id_watermark(50);
        assert_eq!(p.alloc_node_id(), HirNodeId::new(50));
        assert_eq!(p.node_id_watermark(), 51);
    }

    #[test]
    fn test_take_restore_node_id_allocator_round_trips_high_water() {
        let mut p = HirProgram::new();
        let before = p.alloc_node_id();
        let mut alloc = p.take_node_id_allocator();
        let minted = alloc.fresh();
        assert_ne!(before, minted);
        p.restore_node_id_allocator(alloc);
        // The next program-minted id must continue past the detached
        // allocator's high-water, never re-issue `minted`.
        let after = p.alloc_node_id();
        assert_ne!(after, minted, "restore advanced the program counter");
    }
}
