//! The cleanup list an exception edge replays on its way out of a frame.
//!
//! # Pipeline role
//!
//! A site that can raise has two exits. The normal one leaves through the
//! statement list, so the owned locals live at that point are released by the
//! ordinary scope-exit statements sema already emitted. The **unwind** one
//! bypasses the statement list entirely: when the callee throws and the
//! exception leaves the frame with no enclosing try-scope, codegen branches
//! straight to the frame's propagation edge. Whatever that edge does not
//! re-emit is leaked — every `Shared<T>` still held, every `T[]` buffer, every
//! heap object with a destructor.
//!
//! [`UnwindEdge`] is the carrier for that list: written by
//! `axle_sema::hir_passes::drop_insertion`, read by codegen's post-call unwind
//! check, and carried by every node that can raise.
//!
//! # Why a field and not a `HirNodeId`-keyed table
//!
//! A side table does not survive a cloned subtree. `inline_trivial` splices a
//! callee body into a call site and generic instantiation clones a template
//! body per instance; both renumber the nodes they copy. The clone gets fresh
//! ids the table has no entry for — the fact is lost and the edge replays
//! nothing — while the old id may be reissued to an unrelated node, which then
//! replays cleanups for bindings it does not own. The first leaks, the second
//! releases a value twice. A field is copied with the node it describes, so
//! neither can happen.
//!
//! # Why one type shared by every raising node
//!
//! The list means the same thing at a call, at an allocation whose constructor
//! throws, at an arena allocation, and at an `await` whose coroutine completes
//! exceptionally. One carrier means one `Default`, one accessor pair, and one
//! place to extend when a sixth raising node appears — rather than five
//! independently-spelled `Vec` fields that can drift on whether "empty" and
//! "unstamped" are the same answer.

use crate::ids::CleanupSetId;
use crate::stmt::HirStmt;

/// The cleanups an unwind edge replays, in the order they must run, and the
/// identity of that set.
///
/// A named struct rather than a bare `Vec` so [`UnwindEdge`]'s boxed form is
/// one allocation of one named thing, and so a second unwind-edge fact lands
/// beside these statements instead of beside the box.
#[derive(Debug, Clone, Default)]
pub struct UnwindCleanups {
    /// The owned-local scope-exit cleanups live at this site, in the LIFO drop
    /// order they must run when the exception leaves the frame.
    pub stmts: Vec<HirStmt>,
    /// Which set of cleanups `stmts` is — see [`CleanupSetId`]. Two sites
    /// replaying the same statements carry the same id, which is what lets
    /// codegen emit one unwind arm for both instead of one each.
    pub id: CleanupSetId,
}

/// The cleanups a raising site replays and the set they belong to, borrowed —
/// the one value an unwind-arm emitter takes, so the statements and their
/// identity cannot be passed apart.
#[derive(Debug, Clone, Copy)]
pub struct UnwindReplay<'a> {
    /// The statements, in the order they run.
    pub stmts: &'a [HirStmt],
    /// The set they belong to; [`CleanupSetId::UNSHAREABLE`] when unstamped.
    pub set: CleanupSetId,
}

impl UnwindReplay<'_> {
    /// The replay of a site with nothing to run — what an edge that was never
    /// stamped stands for, and what a raising site with no owned local around
    /// it replays.
    pub const NONE: UnwindReplay<'static> = UnwindReplay {
        stmts: &[],
        set: CleanupSetId::UNSHAREABLE,
    };
}

/// What a raising node knows about its own unwind edge.
///
/// # Which way "conservative" runs
///
/// The default is **absent**: no cleanups replayed. It protects against
/// releasing a binding the normal path already released — a double free — and
/// it costs a leak of every owned local live at the site, on the throwing path
/// only. That is the correct direction for a value the analysis has not run
/// over, and it is also the honest answer for the overwhelming majority of
/// sites, which hold no owned local at all.
///
/// # Boxed, and absent by default
///
/// A [`Vec`] is three words, and these payloads sit on every allocation and
/// every `await` in the program while only a minority of sites ever hold a
/// cleanup. Carried inline the list would widen each of those nodes for a fact
/// they never hold; behind one pointer the unstamped case costs a word and no
/// allocation. `None` and "nothing to replay" are the same statement, so
/// [`Self::set`] with an empty list stores nothing.
#[derive(Debug, Clone, Default)]
pub struct UnwindEdge {
    /// `None` until a pass stamps a non-empty list — see the type doc for why
    /// absence and emptiness are deliberately the same state.
    inner: Option<Box<UnwindCleanups>>,
}

impl UnwindEdge {
    /// [`Self::cleanups`] with the set it belongs to — the one value an
    /// unwind-arm emitter takes, so the statements and their identity cannot
    /// be passed apart.
    pub fn replay(&self) -> UnwindReplay<'_> {
        UnwindReplay {
            stmts: self.cleanups(),
            set: self
                .inner
                .as_ref()
                .map_or(CleanupSetId::UNSHAREABLE, |c| c.id),
        }
    }

    /// The cleanups this edge replays; empty when nothing was stamped.
    ///
    /// Consumers read through this rather than reaching for the option, so an
    /// unstamped node and a node stamped with an empty list answer identically.
    pub fn cleanups(&self) -> &[HirStmt] {
        self.inner.as_ref().map_or(&[], |c| &c.stmts)
    }

    /// Whether this edge replays nothing — true for every unstamped node.
    pub fn is_empty(&self) -> bool {
        self.cleanups().is_empty()
    }

    /// Replace the stamped list and the set it belongs to. An empty list stores
    /// nothing — and no id either, so "nothing to replay" and "nothing
    /// stamped" stay one state.
    pub fn set(&mut self, stmts: Vec<HirStmt>, id: CleanupSetId) {
        if stmts.is_empty() {
            self.inner = None;
            return;
        }
        self.inner = Some(Box::new(UnwindCleanups { stmts, id }));
    }

    /// The stamped list, for an edit that applies to **this site alone**. The
    /// set identity is dropped: a list edited apart from its twins is no longer
    /// a list they replay, so the site gets an arm of its own.
    pub fn cleanups_mut(&mut self) -> &mut Vec<HirStmt> {
        let cleanups = self.inner.get_or_insert_with(Box::default);
        cleanups.id = CleanupSetId::UNSHAREABLE;
        &mut cleanups.stmts
    }

    /// The stamped list, for an edit the caller applies to **every site of the
    /// set** — a function of the statement or of the binding it names, never of
    /// where the site sits. The identity is kept, and the caller answers for it:
    /// an edit that reached one site of a set and not its twins would have the
    /// shared arm replay the other site's list.
    pub fn cleanups_mut_keeping_set(&mut self) -> &mut Vec<HirStmt> {
        &mut self.inner.get_or_insert_with(Box::default).stmts
    }

    /// Take the stamped list, leaving the edge unstamped. Used by a
    /// transformation that moves a raising node into a different frame and must
    /// carry its cleanups with it rather than duplicate them.
    pub fn take(&mut self) -> Vec<HirStmt> {
        self.inner.take().map(|c| c.stmts).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::stmt::HirStmtKind;

    fn a_cleanup() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, Span::dummy())
    }

    #[test]
    fn test_unwind_edge_default_replays_nothing() {
        // The conservative direction: a leak on the throwing path, never a
        // second release of a binding the normal path already dropped.
        let e = UnwindEdge::default();
        assert!(e.is_empty());
        assert!(e.cleanups().is_empty());
    }

    #[test]
    fn test_unwind_edge_set_then_read_returns_the_stamped_order() {
        let mut e = UnwindEdge::default();
        e.set(vec![a_cleanup(), a_cleanup()], CleanupSetId::UNSHAREABLE);
        assert_eq!(e.cleanups().len(), 2);
        assert!(!e.is_empty());
    }

    #[test]
    fn test_unwind_edge_an_empty_stamp_is_the_unstamped_state() {
        // The failure this closes: two spellings of "nothing to replay", one of
        // which allocates and reads as "the analysis ran and found none" while
        // the other reads as "the analysis never ran". Consumers cannot act on
        // the difference, so the representation does not offer one.
        let mut e = UnwindEdge::default();
        e.set(vec![a_cleanup()], CleanupSetId::UNSHAREABLE);
        e.set(Vec::new(), CleanupSetId::UNSHAREABLE);
        assert!(e.is_empty());
        assert!(e.inner.is_none());
    }

    #[test]
    fn test_unwind_edge_take_leaves_the_node_unstamped() {
        let mut e = UnwindEdge::default();
        e.set(vec![a_cleanup()], CleanupSetId::UNSHAREABLE);
        let taken = e.take();
        assert_eq!(taken.len(), 1);
        assert!(e.is_empty());
    }

    #[test]
    fn test_unwind_edge_cleanups_mut_drops_the_set_identity() {
        let mut e = UnwindEdge::default();
        e.set(vec![a_cleanup()], CleanupSetId::shared(1));
        e.cleanups_mut().push(a_cleanup());
        assert!(!e.replay().set.is_shared());
    }

    #[test]
    fn test_unwind_edge_cleanups_mut_keeping_set_keeps_the_identity() {
        let mut e = UnwindEdge::default();
        e.set(vec![a_cleanup()], CleanupSetId::shared(1));
        e.cleanups_mut_keeping_set().push(a_cleanup());
        assert_eq!(e.replay().set, CleanupSetId::shared(1));
    }

    #[test]
    fn test_unwind_edge_cleanups_mut_allocates_on_first_write() {
        let mut e = UnwindEdge::default();
        assert!(e.inner.is_none());
        e.cleanups_mut().push(a_cleanup());
        assert_eq!(e.cleanups().len(), 1);
    }
}
