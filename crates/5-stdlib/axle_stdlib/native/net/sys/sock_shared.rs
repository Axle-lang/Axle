//! What a socket's owner and the workers waiting on it share: the close marks
//! and the right to close the descriptor.
//!
//! # Pipeline role
//!
//! A worker running a blocking read or write holds a [`Lease`], never the
//! [`Sock`](super::Sock): the last owner's `Drop` releases the reactor
//! registrations of the thread it runs on, and a worker armed none. The lease
//! is what keeps the descriptor open without owning it.
//!
//! # Entry / exit invariants
//!
//! Entry: one owner (the `Sock`) and any number of leases, each taken while a
//! holder of the descriptor was live — the owner itself, or a lease being
//! cloned.
//!
//! Exit: the descriptor is closed exactly once, by whichever of the owner's
//! release and the last lease's drop comes second. A handle number is therefore
//! never returned to the system while a worker may still pass it to a `recv` or
//! a `send`, so a concurrent open that reuses the number cannot have a stranger
//! read or write its socket.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use axle_runtime::coro::RawSocketHandle;

use super::sys;

/// Set in [`SockShared::holders`] once the owner released the descriptor.
const OWNER_GONE: usize = 1;

/// What one live lease adds to [`SockShared::holders`], above the owner bit.
const ONE_LEASE: usize = 2;

/// The state shared by a socket's owner and its leases.
///
/// The two marks are per direction: closing the input stream must end a read
/// and leave a write alone, and the reverse.
#[derive(Debug)]
pub(super) struct SockShared {
    raw: RawSocketHandle,
    read_closed: AtomicBool,
    write_closed: AtomicBool,
    /// The owner bit and the lease count, in one word so the owner's release
    /// and the last lease's drop decide on a single read-modify-write which of
    /// them closes.
    holders: AtomicUsize,
}

impl SockShared {
    /// The shared state of a descriptor its owner has just taken.
    pub(super) fn new(raw: RawSocketHandle) -> Arc<SockShared> {
        Arc::new(SockShared {
            raw,
            read_closed: AtomicBool::new(false),
            write_closed: AtomicBool::new(false),
            holders: AtomicUsize::new(0),
        })
    }

    /// End reads: the mark goes up before any shutdown, so a waiter the
    /// shutdown wakes already reads it.
    pub(super) fn mark_read_closed(&self) {
        self.read_closed.store(true, Ordering::Release);
    }

    /// End writes; see [`SockShared::mark_read_closed`].
    pub(super) fn mark_write_closed(&self) {
        self.write_closed.store(true, Ordering::Release);
    }

    /// Whether reads on this socket were ended.
    pub(super) fn is_read_closed(&self) -> bool {
        self.read_closed.load(Ordering::Acquire)
    }

    /// Whether writes on this socket were ended.
    pub(super) fn is_write_closed(&self) -> bool {
        self.write_closed.load(Ordering::Acquire)
    }

    /// A lease on the descriptor, taken by the owner through `&Sock`: the owner
    /// is live, so the descriptor cannot have been closed yet.
    pub(super) fn lease(self: &Arc<Self>) -> Lease {
        self.holders.fetch_add(ONE_LEASE, Ordering::AcqRel);
        Lease {
            shared: Arc::clone(self),
        }
    }

    /// The owner lets the descriptor go. Closed here when no lease is out;
    /// otherwise by the last lease's drop.
    pub(super) fn release_owner(&self) {
        let before = self.holders.fetch_or(OWNER_GONE, Ordering::AcqRel);
        if before / ONE_LEASE == 0 {
            sys::close(self.raw);
        }
    }
}

/// A claim on a socket's descriptor that keeps it open without owning it.
#[derive(Debug)]
pub(super) struct Lease {
    shared: Arc<SockShared>,
}

impl Lease {
    /// The descriptor, open for as long as this lease lives.
    pub(super) fn raw(&self) -> RawSocketHandle {
        self.shared.raw
    }

    /// The marks the owner raises.
    pub(super) fn marks(&self) -> &SockShared {
        &self.shared
    }
}

impl Clone for Lease {
    /// Taken from a lease already held, so the descriptor is open whatever the
    /// owner did meanwhile.
    fn clone(&self) -> Self {
        self.shared.holders.fetch_add(ONE_LEASE, Ordering::AcqRel);
        Lease {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Drop for Lease {
    /// The last lease to go after the owner closes the descriptor the owner
    /// left to it.
    fn drop(&mut self) {
        let before = self.shared.holders.fetch_sub(ONE_LEASE, Ordering::AcqRel);
        if before == ONE_LEASE | OWNER_GONE {
            sys::close(self.shared.raw);
        }
    }
}
