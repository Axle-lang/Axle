//! The release a name inherits when a store moves another name off the backing
//! they shared.
//!
//! It registers a scope-exit entry, so it belongs beside the claim door rather
//! than at the site that noticed the move, and it refuses the case where
//! registering would release something the ledger does not say it owes.
//!
//! Entry: the walker mid-walk. Exit: at most one entry registered per call, and
//! none when the door refuses.

use axle_hir_core::ids::LocalId;

use super::Backed;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ScopeSerial;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Register the release `next` inherited when a store moved another name
    /// off the backing they shared, in the block `scope` names.
    ///
    /// The ledger moved the filing itself (`ReleaseLedger::repoint` hands it to
    /// the first name left on the backing); this registers the entry that
    /// filing earns. Refused, answering `false`, when `next` does not hold the
    /// filing: an entry with no filing behind it is a second release.
    pub(in crate::hir_passes::memory::drop_insertion) fn file_inherited_release(
        &mut self,
        next: LocalId,
        scope: ScopeSerial,
    ) -> bool {
        if !self.releases.holds_release(&Backed::Local(next)) {
            return false;
        }
        self.register_cleanup_in(next, scope);
        true
    }
}
