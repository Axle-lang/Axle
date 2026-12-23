//! The single door that mints a task handle, and the one fact a carrier other
//! than the one holding the task's row has to be able to read.
//!
//! Entry: a caller that is about to file, publish or launch a task asks for a
//! handle, naming the carrier that will own it. Exit: a fresh `i64` that
//! already carries its owner — [`owner_of`] answers for it from the handle's
//! own bits, before the caller has done anything else with it.
//!
//! The owner answers *where a task's result goes*: the carrier that minted the
//! row settles it, forever, whether or not it ran the task itself. Where a
//! parked task's *block* is, which can differ from the owner, is not kept here:
//! a waiter names the thread that parked it ([`crate::wait::Waiter`]).
//!
//! # The owner is in the handle
//!
//! A handle is a sequence number in its low [`OWNER_SHIFT`] bits and its
//! owner's tag above them: zero for [`HandleOwner::Unbound`], a carrier's index
//! plus one otherwise. So the owner is written once, at the mint, by the one
//! function that mints — and read by anybody, from any thread, with no table,
//! no lock and nothing that grows. A table would be written on every mint of
//! every handle, the IO, timer and offload ones included, and nothing would
//! ever know when to take an entry out: a server that reads a million times
//! would carry a million entries.
//!
//! The sequence is process-global and never reused, so no two handles are ever
//! equal — not across owners either, since the sequence alone already differs.

use core::sync::atomic::{AtomicI64, Ordering};

use axle_common::abi::NO_TASK_HANDLE;

use crate::carrier_id::CarrierId;
use crate::carrier_registry::peek_carrier;

/// Where a handle's owner tag starts. The bits below are the sequence number:
/// room for more handles than a process mints, with the tag's fifteen bits
/// above it far wider than the carrier count, and bit 63 left clear so every
/// handle is positive and [`NO_TASK_HANDLE`] stays the "no handle" value
/// generated code uses for a failed launch.
pub(crate) const OWNER_SHIFT: u32 = 48;

/// The sequence-number bits of a handle.
const SEQUENCE_MASK: i64 = (1 << OWNER_SHIFT) - 1;

/// The next sequence number the process will mint. Starts just above
/// [`NO_TASK_HANDLE`], so no handle is it.
static NEXT_SEQUENCE: AtomicI64 = AtomicI64::new(NO_TASK_HANDLE + 1);

/// Which carrier owns a handle.
///
/// A handle minted by a thread that is not a carrier — the coroutine, IO and
/// offload handles a program's own `main` frame mints — is [`Unbound`]: it is
/// owned by the thread-local table that minted it, and no other carrier's table
/// holds its row.
///
/// A task such a thread lends to the pool is the one whose block leaves it, and
/// its result goes home through the inbox [`crate::loan`] recorded.
///
/// [`Unbound`]: HandleOwner::Unbound
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HandleOwner {
    /// A carrier owns the row and is the one that settles it.
    Carrier(CarrierId),
    /// No carrier owns the row: it stays on the thread that minted it, even
    /// while a carrier runs the task on loan.
    Unbound,
}

impl HandleOwner {
    /// The owner a handle minted on this thread right now would have.
    ///
    /// A peek: a thread that is not a carrier does not become one by minting a
    /// handle, and minting must not boot the carrier pool.
    pub(crate) fn current() -> Self {
        match peek_carrier() {
            Some(id) => HandleOwner::Carrier(id),
            None => HandleOwner::Unbound,
        }
    }

    /// The tag a handle carries for this owner.
    fn tag(self) -> i64 {
        match self {
            HandleOwner::Unbound => 0,
            HandleOwner::Carrier(id) => id.index() as i64 + 1,
        }
    }
}

/// Whose table holds the row of the task or coroutine a carrier is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunOrigin {
    /// This thread's own: it minted the handle and it runs the body.
    Owned,
    /// Another thread's, which keeps a marker row meanwhile: this carrier runs
    /// the body on loan, and the owner is where the result is owed, a peer
    /// carrier or a thread outside the pool ([`HandleOwner::Unbound`]).
    Borrowed(HandleOwner),
}

/// Mint the next handle, carrying `owner`.
///
/// The one place a handle is allocated: callers that have a carrier to name
/// pass it, and callers that do not pass [`HandleOwner::current`]. A sequence
/// that ran out of bits, or a carrier index past the tag's, is a corrupt
/// program state with no user-level answer, which is what the abort states.
pub(crate) fn mint_handle(owner: HandleOwner) -> i64 {
    let sequence = NEXT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let tag = owner.tag();
    if sequence > SEQUENCE_MASK || tag > (i64::MAX >> OWNER_SHIFT) {
        crate::diag::abort_with_diag(format_args!(
            "the task handle space is exhausted (sequence {sequence}, carrier tag {tag})"
        ));
    }
    (tag << OWNER_SHIFT) | sequence
}

/// The carrier that owns `handle`, or `None` for a value no mint produced.
///
/// Read from the handle's own bits; a value no mint produced answers `None`.
/// The carrier step
/// ([`crate::carrier::run_step`]) reads it to tell a borrowed task from its
/// own.
pub(crate) fn owner_of(handle: i64) -> Option<HandleOwner> {
    let sequence = handle & SEQUENCE_MASK;
    if handle <= 0 || sequence == 0 || sequence >= NEXT_SEQUENCE.load(Ordering::Relaxed) {
        return None;
    }
    match handle >> OWNER_SHIFT {
        0 => Some(HandleOwner::Unbound),
        tag => u32::try_from(tag - 1)
            .ok()
            .map(|index| HandleOwner::Carrier(CarrierId::new(index))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mint_handle_binds_the_new_handle_to_its_owner() {
        let handle = mint_handle(HandleOwner::Carrier(CarrierId::new(3)));
        assert_eq!(
            owner_of(handle),
            Some(HandleOwner::Carrier(CarrierId::new(3)))
        );
    }

    #[test]
    fn test_mint_handle_never_hands_out_the_same_handle_twice() {
        let first = mint_handle(HandleOwner::Unbound);
        let second = mint_handle(HandleOwner::Unbound);
        assert!(second > first, "{second} must follow {first}");
    }

    #[test]
    fn test_owner_of_an_unbound_handle_is_none() {
        // A handle nobody minted: the answer is "no owner", never a guess.
        assert_eq!(owner_of(i64::MAX - 7), None);
    }

    /// Every owner round-trips through the handle's bits, the unbound one and
    /// the highest carrier index included, and every handle is positive.
    #[test]
    fn test_every_owner_round_trips_through_the_handle() {
        for owner in [
            HandleOwner::Unbound,
            HandleOwner::Carrier(CarrierId::new(0)),
            HandleOwner::Carrier(CarrierId::new(63)),
            HandleOwner::Carrier(CarrierId::new(1000)),
        ] {
            let handle = mint_handle(owner);
            assert!(handle > 0, "{handle} must be positive");
            assert_eq!(owner_of(handle), Some(owner));
        }
    }

    /// Handles of different owners never collide: the sequence alone differs.
    #[test]
    fn test_handles_of_different_owners_are_distinct() {
        let a = mint_handle(HandleOwner::Carrier(CarrierId::new(2)));
        let b = mint_handle(HandleOwner::Unbound);
        assert_ne!(a & SEQUENCE_MASK, b & SEQUENCE_MASK);
        assert_ne!(a, b);
    }

    /// A handle nobody minted yet answers no owner, even with a well-formed
    /// tag — the sequence part is what says whether a mint produced it.
    #[test]
    fn test_owner_of_a_handle_from_the_future_is_none() {
        let future = (1i64 << OWNER_SHIFT) | (SEQUENCE_MASK - 1);
        assert_eq!(owner_of(future), None);
        assert_eq!(owner_of(0), None);
        assert_eq!(owner_of(-5), None);
    }
}
