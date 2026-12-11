//! The two releases filed without a claim of their own: a filing the ledger
//! already moved onto a name, and a task handle nobody joins.
//!
//! Both register a scope-exit entry, so both belong beside the claim door
//! rather than at the site that noticed them. The inherited filing refuses the
//! case where registering would release something the ledger does not say it
//! owes; the abandoned handle has no claim behind it and is refused only for a
//! local the abandoned-handle scan did not name.
//!
//! Entry: the walker mid-walk. Exit: at most one entry registered per call,
//! and none when the door refuses.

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

    /// Register the scope-exit release of a task handle no join consumes,
    /// answering whether `local` is one.
    ///
    /// A handle is a scalar index into the task table, not storage the ledger
    /// collapses, so no claim stands behind it; what this refuses is a local
    /// the abandoned-handle scan did not name.
    pub(in crate::hir_passes::memory::drop_insertion) fn file_abandoned_handle_release(
        &mut self,
        local: LocalId,
    ) -> bool {
        if !self.abandoned_futures.contains(&local) {
            return false;
        }
        self.register_cleanup(local);
        true
    }
}
