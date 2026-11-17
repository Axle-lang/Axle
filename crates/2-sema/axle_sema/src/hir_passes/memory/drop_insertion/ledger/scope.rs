//! What one block owes at exit.
//!
//! # Pipeline role
//!
//! `walk::walker::Walker` keeps the frames of the blocks it is inside in the
//! kernel's [`ExitFrames`](axle_sema_kernel::ownership::ExitFrames), which owns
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

use axle_hir::{AllocEscape, HirStmt, LocalId};

/// Which block a cleanup frame is.
///
/// A cleanup can be registered from somewhere other than the declaration — a
/// field store hands an abandoned buffer to the local that still reads it — and
/// the release then belongs to *that local's* block, not to the one the store
/// sits in. Depth alone cannot say so: a sibling block reopens at the same
/// depth, and registering there releases a binding on a path that never wrote
/// it.
pub(in super::super) use axle_sema_kernel::ownership::FrameSerial as ScopeSerial;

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
    /// The body of a source `defer`, taken over at its registration point.
    /// It is emitted at every exit this frame reaches, ahead of every
    /// release registered before it.
    Defer(Box<HirStmt>),
}

impl CleanupEntry {
    /// The binding this entry releases, `None` for a deferred body — the view
    /// every caller that reasons about *locals* wants.
    pub(in super::super) fn released_local(&self) -> Option<LocalId> {
        match self {
            CleanupEntry::Release(local) | CleanupEntry::ReleaseAfterTasks(local) => Some(*local),
            CleanupEntry::Defer(_) => None,
        }
    }

    /// Which exits of the frame run this entry.
    pub(in super::super) fn exit_paths(&self) -> ExitPaths {
        match self {
            CleanupEntry::ReleaseAfterTasks(_) => ExitPaths::NormalExitsOnly,
            CleanupEntry::Release(_) | CleanupEntry::Defer(_) => ExitPaths::EveryExit,
        }
    }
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
}

impl ExitPaths {
    /// The exits that run the release of an allocation carrying `escape`, or
    /// `None` when the frame owes it nothing: its new owner releases it.
    pub(in super::super) fn owed_for(escape: AllocEscape) -> Option<Self> {
        match escape {
            AllocEscape::Confined | AllocEscape::OutlivesItsSlot => Some(ExitPaths::EveryExit),
            AllocEscape::EscapesToJoinedTasks => Some(ExitPaths::NormalExitsOnly),
            AllocEscape::Unproven | AllocEscape::Escapes => None,
        }
    }
}
