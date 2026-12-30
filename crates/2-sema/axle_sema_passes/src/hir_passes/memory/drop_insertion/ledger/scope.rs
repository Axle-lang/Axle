//! What one block owes at exit.
//!
//! # Pipeline role
//!
//! `walk::walker::Walker` keeps the frames of the blocks it is inside in the
//! kernel's [`ExitFrames`](axle_sema_ownership::exits::ExitFrames), which owns
//! their identity, their nesting and the slice of them each way out runs. This
//! module is what those frames hold: a binding the block releases or a `defer`
//! body it runs, interleaved in a single list — because "which of the two runs
//! first" has exactly one correct answer, registration order reversed, and no
//! pair of separate lists can express it.
//!
//! # Entry / exit invariants
//!
//! Entry: an entry is filed through `register_cleanup*` or `register_defer`.
//! Exit: nothing leaves a frame except through `drop_scope_entry` or the frame
//! closing, so this order and the release ledger say the same thing about who
//! releases what.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::stmt::HirStmt;

/// Which block a cleanup frame is.
///
/// A cleanup can be registered from somewhere other than the declaration — a
/// field store hands an abandoned buffer to the local that still reads it — and
/// the release then belongs to *that local's* block, not to the one the store
/// sits in. Depth alone cannot say so: a sibling block reopens at the same
/// depth, and registering there releases a binding on a path that never wrote
/// it.
pub(in super::super) use axle_sema_ownership::exits::FrameSerial as ScopeSerial;

/// One thing a block owes at exit.
///
/// The two kinds share one list because "which of them runs first" has
/// exactly one correct answer — **registration order, reversed** — and no
/// separate list can express it. A `defer` written after a declaration is,
/// by construction, code that may read what was declared, so it runs before
/// that binding is released; a declaration written after a `defer` creates a
/// resource that `defer` cannot name, so releasing it first is right. One
/// LIFO gives both.
#[derive(Debug, Clone)]
pub(in super::super) enum CleanupEntry {
    /// A binding this block releases. The release *shape* is resolved at
    /// emit time from `local_tys` and the plan the ledger holds.
    Release(LocalId),
    /// A binding this block releases at its normal exits only, because tasks
    /// launched on it were awaited by then: a path that leaves by raising may
    /// leave one running, and the release would free the object under it.
    ReleaseAfterTasks(LocalId),
    /// A binding this block releases where it is left by raising only.
    ReleaseOnRaise(LocalId),
    /// The body of a source `defer`, taken over at its registration point.
    /// It is emitted at every exit this frame reaches, ahead of every
    /// release registered before it.
    Defer(Box<HirStmt>),
    /// The release of a field a raising constructor has written, run only
    /// where the constructor raises: on a normal exit the object is built and
    /// its destructor owns the field. The statements are a template, copied
    /// with fresh node ids at each unwind edge that runs them.
    ReleaseWrittenField(Vec<HirStmt>),
}

impl CleanupEntry {
    /// The binding this entry releases, `None` for a deferred body — the view
    /// every caller that reasons about *locals* wants.
    pub(in super::super) fn released_local(&self) -> Option<LocalId> {
        match self {
            CleanupEntry::Release(local)
            | CleanupEntry::ReleaseAfterTasks(local)
            | CleanupEntry::ReleaseOnRaise(local) => Some(*local),
            CleanupEntry::Defer(_) | CleanupEntry::ReleaseWrittenField(_) => None,
        }
    }

    /// `true` when this entry releases one of `locals`.
    pub(in super::super) fn releases_one_of(&self, locals: &HashSet<LocalId>) -> bool {
        self.released_local()
            .is_some_and(|local| locals.contains(&local))
    }

    /// `true` for the body of a source `defer`: user code, which the chain it
    /// sits in may not reorder around a value the exit evaluates.
    pub(in super::super) fn is_deferred_body(&self) -> bool {
        matches!(self, CleanupEntry::Defer(_))
    }

    /// Which exits of the frame run this entry.
    pub(in super::super) fn exit_paths(&self) -> ExitPaths {
        match self {
            CleanupEntry::ReleaseAfterTasks(_) => ExitPaths::NormalExitsOnly,
            CleanupEntry::ReleaseOnRaise(_) | CleanupEntry::ReleaseWrittenField(_) => {
                ExitPaths::RaisingExitsOnly
            }
            CleanupEntry::Release(_) | CleanupEntry::Defer(_) => ExitPaths::EveryExit,
        }
    }
}

/// Which way a frame is left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in super::super) enum ExitEdge {
    /// The exits the body takes on purpose: a fall-through, a `return`, a jump.
    #[default]
    Normal,
    /// An unwind edge or a `throw`.
    Raising,
}

/// What decided that a name owes a release, which says where it runs among the deferred
/// bodies of its block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum DecidedBy {
    /// Its declaration: the release runs in the reverse order of what the block wrote.
    Declaration,
    /// A later store. A `defer` written in between may read the value, so the release
    /// waits for every deferred body of the block.
    Store,
}

/// Which exits of a frame run an entry registered in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ExitPaths {
    /// Every exit: a fall-through, a `return`, a jump out, and each unwind edge
    /// and `throw` that leaves the frame.
    EveryExit,
    /// The exits the body takes on purpose. An unwind edge and a `throw` skip
    /// the entry, which leaks what it releases on those paths and frees it on
    /// none.
    NormalExitsOnly,
    /// The unwind edges and `throw`s that leave the frame. A normal exit skips
    /// the entry: the storage it releases belongs to whatever the body built.
    RaisingExitsOnly,
}

impl ExitPaths {
    /// Whether an entry registered for these paths runs when the frame is left
    /// by `edge`: the one rule every emitter and every raise reads.
    pub(in super::super) fn runs_on(self, edge: ExitEdge) -> bool {
        match (self, edge) {
            (ExitPaths::EveryExit, _) => true,
            (ExitPaths::NormalExitsOnly, ExitEdge::Normal) => true,
            (ExitPaths::NormalExitsOnly, ExitEdge::Raising) => false,
            (ExitPaths::RaisingExitsOnly, ExitEdge::Normal) => false,
            (ExitPaths::RaisingExitsOnly, ExitEdge::Raising) => true,
        }
    }
}
