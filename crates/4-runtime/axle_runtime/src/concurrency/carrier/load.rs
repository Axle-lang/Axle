//! What each carrier's row says about its load, and the placement decisions
//! read from it.
//!
//! A carrier writes only its own row — how many unfinished tasks it holds, and
//! its [`CarrierPhase`] — and every carrier reads all of them to decide where a
//! published task goes: which carrier a publish wakes ([`wake_a_taker`]),
//! whether a carrier steps aside ([`defers_to_peer`]), whether an owner may take
//! its own task back ([`a_peer_may_take`]). The rules themselves are pure and
//! live in [`crate::carrier_deference`]; this module gathers the snapshot they
//! judge.
//!
//! The reads are `Relaxed` hints for a placement decision. What orders a wake
//! against a wait is the injector's lock and the inbox's: a carrier marks itself
//! waiting before it looks at the queue, and a publisher reads the marks after
//! its push — see [`crate::injector`].

use core::sync::atomic::Ordering;

use super::{peek_carrier, started, CarrierHandle, Registry};
use crate::carrier_deference::{defers, least_loaded_taker, Backlog, CarrierPhase, PeerLoad};
use crate::carrier_id::CarrierId;

/// This carrier has taken a task off the injector, a peer's or its own: it
/// holds one more, and a claim on it is spent.
///
/// Called under the injector's lock. Until both are written the carrier reads
/// as holding nothing and as no longer claimed, and a peer judging deference
/// in that window takes the next task of a burst instead of leaving it here.
pub(crate) fn note_taken() {
    with_own_row(|row| {
        row.held.fetch_add(1, Ordering::Relaxed);
        row.phase.enter(CarrierPhase::Busy);
    });
}

/// This carrier is about to run a task of its own while a publish's claim on it
/// is unspent. `true` when there was a claim to give up, and so a wake the
/// caller must pass on — see [`crate::carrier_deference`].
pub(crate) fn give_up_claim() -> bool {
    let mut gave_up = false;
    with_own_row(|row| gave_up = row.phase.spend_claim());
    gave_up
}

/// A task whose block this carrier held has finished. Saturating: a task a
/// single carrier filed for itself, with no pool to publish to, was never
/// counted in.
pub(crate) fn note_finished() {
    with_own_row(|row| {
        let _ = row
            .held
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
    });
}

/// Mark this carrier as waiting for work for as long as the returned guard
/// lives — the phase a publish picks the carrier it wakes from. Entering it
/// also gives back a claim a publish made on this carrier and the queue did not
/// honour: the carrier is a candidate again.
pub(crate) fn waiting_for_work() -> WaitingForWork {
    with_own_row(|row| row.phase.enter(CarrierPhase::Waiting));
    WaitingForWork
}

/// See [`waiting_for_work`].
pub(crate) struct WaitingForWork;

/// A claim survives the end of the wait — see
/// [`crate::carrier_deference::AtomicPhase::stop_waiting`]:
/// a claimed carrier is on its way to the queue, and reading it as busy would
/// have its peers take the task it was woken for. It is spent at the queue, or
/// at the first task of its own the carrier runs instead ([`give_up_claim`]).
impl Drop for WaitingForWork {
    fn drop(&mut self) {
        with_own_row(|row| row.phase.stop_waiting());
    }
}

/// This carrier's loop has ended, or never began: no peer leaves a task to it
/// from here on.
///
/// Called by the peer loop on every exit, and by the teardown of any carrier
/// thread the runtime ends — the booting carrier included, when it is a thread
/// other than a `Thread::run` worker, which is never carrier 0. A thread that is
/// no carrier retires nothing. A row that stayed a candidate after its thread was gone
/// would read as the least loaded idle carrier for ever, and every loaded peer
/// would defer to it; a retired row is also one no result or wake is posted to
/// any more ([`super::inbox_of`]).
pub(crate) fn retire() {
    with_own_row(|row| row.phase.retire());
}

/// Whether this carrier should leave the next task of `backlog` to a peer — the
/// pool's loads, read here, judged by [`defers`], which also says why deferring
/// cannot strand the task.
pub(crate) fn defers_to_peer(backlog: Backlog) -> bool {
    let (Some(me), Some(registry)) = (peek_carrier(), started()) else {
        return false;
    };
    let Some(mine) = registry.carriers.get(me.index()) else {
        return false;
    };
    defers(
        mine.held.load(Ordering::Relaxed),
        me,
        backlog,
        loads(registry),
    )
}

/// Wake the carrier a published task is for — [`least_loaded_taker`] over the
/// pool, `skip` excluded — by claiming it and nudging the inbox it parks on.
///
/// The claim is what makes a burst spread: the claimed carrier leaves the
/// candidates until it has looked at the queue, so the next publish picks
/// another. A lost claim needs no skip list — the fresh snapshot already reads
/// that carrier as no candidate — and the retries are bounded by the pool's
/// size, since a carrier that keeps returning to waiting keeps looking at the
/// queue itself.
pub(crate) fn wake_a_taker(skip: &[CarrierId]) {
    let Some(registry) = started() else {
        return;
    };
    for _ in 0..registry.carriers.len() {
        let Some(id) = least_loaded_taker(skip, loads(registry)) else {
            return;
        };
        let Some(row) = registry.carriers.get(id.index()) else {
            return;
        };
        if row.phase.claim() {
            row.inbox.nudge();
            return;
        }
    }
}

/// Whether some carrier other than this one may still take a task this carrier
/// published — one waiting for work, starting, or already woken for a publish.
///
/// The owner's reclaim waits on it: an owner that took its task back while a
/// peer was still on its way to the queue — its thread starting, or its wake in
/// flight — would run the task on itself for no better reason than that the
/// peer was slower than the grace.
pub(crate) fn a_peer_may_take() -> bool {
    let (Some(me), Some(registry)) = (peek_carrier(), started()) else {
        return false;
    };
    registry.carriers.iter().any(|peer| {
        peer.id != me
            && match peer.phase.load() {
                CarrierPhase::Starting | CarrierPhase::Waiting | CarrierPhase::Claimed => true,
                CarrierPhase::Busy | CarrierPhase::Retired => false,
            }
    })
}

/// The pool's rows as the placement rules read them.
fn loads(registry: &Registry) -> impl Iterator<Item = PeerLoad> + '_ {
    registry.carriers.iter().map(|peer| PeerLoad {
        id: peer.id,
        phase: peer.phase.load(),
        held: peer.held.load(Ordering::Relaxed),
    })
}

/// Run `f` on this carrier's row, when this thread is a carrier of a built pool.
fn with_own_row(f: impl FnOnce(&CarrierHandle)) {
    if let (Some(me), Some(registry)) = (peek_carrier(), started()) {
        if let Some(row) = registry.carriers.get(me.index()) {
            f(row);
        }
    }
}
