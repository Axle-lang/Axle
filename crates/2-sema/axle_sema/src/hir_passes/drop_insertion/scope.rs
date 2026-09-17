//! The cleanup frame: what one block owes at exit, and which block it is.
//!
//! # Pipeline role
//!
//! [`super::Walker`] keeps a stack of these, one per block it enters. A frame
//! carries the bindings that block releases and the `defer` bodies it runs,
//! interleaved in a single list — because "which of the two runs first" has
//! exactly one correct answer, registration order reversed, and no pair of
//! separate lists can express it.
//!
//! # Entry / exit invariants
//!
//! Entry: a frame is pushed on block entry with a serial no other frame of this
//! function walk has held. Exit: nothing is added except through
//! `register_cleanup*` and nothing leaves except through `drop_scope_entry`, so
//! this order and the release ledger say the same thing about who releases
//! what.

use axle_hir::{HirStmt, LocalId};

/// Which block a cleanup frame is.
///
/// A newtype and not a bare `u32`, because it is an identifier and travels
/// beside one: `register_cleanup_in(local, serial)` takes a `LocalId` and this,
/// and two bare integers in that position are a swap the compiler would accept
/// and nothing would report — a release registered against the wrong block is
/// a free on a path that never made the allocation.
///
/// Minted in the order blocks are entered and never reused within one function
/// walk, so "is that block still open" is a lookup rather than an assumption
/// about depth: a sibling block reopens at the same depth.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct ScopeSerial(pub(super) u32);

impl ScopeSerial {
    /// The serial after this one.
    pub(super) fn next(self) -> Self {
        ScopeSerial(self.0 + 1)
    }
}

/// One block's cleanup frame: which bindings it releases, and **which block it
/// is**.
///
/// The identity is the load-bearing half. A cleanup can be registered from
/// somewhere other than the declaration — a field store hands an abandoned
/// buffer to the local that still reads it — and the release then belongs to
/// *that local's* block, not to the one the store sits in. Depth alone cannot
/// say so: a sibling block reopens at the same depth, and registering there
/// releases a binding on a path that never wrote it.
pub(super) struct CleanupScope {
    pub(super) serial: ScopeSerial,
    /// What this block owes at exit, in registration order.
    pub(super) entries: Vec<CleanupEntry>,
}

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
pub(super) enum CleanupEntry {
    /// A binding this block releases. The release *shape* is resolved at
    /// emit time from `local_tys` and the plan the ledger holds.
    Release(LocalId),
    /// The body of a source `defer`, taken over at its registration point.
    /// It is emitted at every exit this frame reaches, ahead of every
    /// release registered before it.
    Defer(Box<HirStmt>),
}

impl CleanupScope {
    /// The bindings this frame releases, in registration order — the view
    /// every caller that reasons about *locals* wants, with the deferred
    /// bodies filtered out.
    pub(super) fn releases(&self) -> impl DoubleEndedIterator<Item = LocalId> + '_ {
        self.entries.iter().filter_map(|e| match e {
            CleanupEntry::Release(id) => Some(*id),
            CleanupEntry::Defer(_) => None,
        })
    }
}
