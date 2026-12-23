//! What the injector decides — who may take a published task, who may take
//! one back, and when a parked carrier has to look again.
//!
//! Entry: the queue [`super`] holds, and this thread's carrier id where the
//! decision is taken per carrier. Exit: the block handed on, or the answer the
//! caller acts on. Every predicate here is a pure function of the queue; the
//! verbs take its lock and never hold it across a wake.
//!
//! The tests at the foot drive the queue through these decisions and through
//! their own bookkeeping ([`super::Queues`]), which is the half the counters
//! exist for.

use alloc::collections::VecDeque;
use core::time::Duration;

use crate::carrier_deference::Backlog;
use crate::carrier_id::CarrierId;
use crate::carrier_registry::{self, peek_carrier};
use crate::handle_bind::HandleOwner;
use crate::os_time::Monotonic;
use crate::task::tcb::TaskControlBlock;

use super::{InjectedTask, Injector, Queues, SendBlock, INJECTOR, RECLAIM_AFTER};

/// The first task `me` may take — its position and its owner — or `None` when
/// there is none.
///
/// A task is takeable by every carrier except the one that owns its row — see
/// the module header. A frame that is not a carrier takes nothing: it has no id
/// to be told apart from the owner by.
fn takeable(queue: &VecDeque<InjectedTask>, me: CarrierId) -> Option<(usize, HandleOwner)> {
    queue
        .iter()
        .enumerate()
        .find(|(_, task)| task.owner != HandleOwner::Carrier(me))
        .map(|(position, task)| (position, task.owner))
}

/// The carrier that owns a published task's row, if a carrier does.
fn owning_carrier(owner: HandleOwner) -> Option<CarrierId> {
    match owner {
        HandleOwner::Carrier(id) => Some(id),
        HandleOwner::Unbound => None,
    }
}

/// The carriers a wake for `owner`'s task must not pick besides `me`: the
/// owner, which never takes its own task. A thread outside the pool is no
/// carrier to skip, so `me` stands in for it.
fn skip_for(me: CarrierId, owner: HandleOwner) -> [CarrierId; 2] {
    [me, owning_carrier(owner).unwrap_or(me)]
}

/// Publish a task for a peer carrier to run.
///
/// # Safety
///
/// `block` must never have been switched into: it is about to cross to another
/// thread, and only a block that has not run is bound to none — see
/// [`SendBlock`].
pub(crate) unsafe fn publish(owner: HandleOwner, block: Box<TaskControlBlock>) {
    // SAFETY: the caller's contract is `SendBlock::new`'s.
    let block = unsafe { SendBlock::new(block) };
    let task = InjectedTask {
        owner,
        block,
        published: Monotonic::now(),
    };
    INJECTOR.push(&mut INJECTOR.queues.lock(), task);
    // After the push is visible, never before: a carrier that marked itself
    // waiting and then found the queue empty is the one this reaches.
    match owning_carrier(owner) {
        Some(id) => carrier_registry::wake_a_taker(&[id]),
        None => carrier_registry::wake_a_taker(&[]),
    }
}

/// Take back the task `handle` names while no carrier has taken it — the
/// awaiter of a task it published, about to wait for a result no peer has
/// started on.
///
/// Running it on the awaiter's own carrier costs nothing a peer would have
/// given: the awaiter has nothing else to do until the result exists. The task
/// leaves the queue under its lock, so a peer either took it first — and this
/// answers `None` — or never sees it; a peer a publish claimed for it finds the
/// queue without it and waits again, as after any reclaim.
///
/// The caller holds the handle's marker row, which is what makes the task its
/// own: handles are never reused, so no other thread's task can answer.
pub(crate) fn withdraw(handle: i64) -> Option<SendBlock> {
    withdraw_from(&INJECTOR, handle)
}

fn withdraw_from(injector: &Injector, handle: i64) -> Option<SendBlock> {
    if injector.looks_empty() {
        return None;
    }
    let mut queues = injector.queues.lock();
    let position = queues
        .queue
        .iter()
        .position(|task| task.block.handle() == handle)?;
    let task = injector.remove(&mut queues, position)?;
    carrier_registry::note_taken();
    Some(task.block)
}

/// Take back a task this carrier published that no peer took within
/// [`RECLAIM_AFTER`] — see the module header. The oldest one first.
/// Not while a peer may still take it — waiting for work, starting, or woken for
/// a publish and on its way ([`carrier_registry::a_peer_may_take`]): the grace
/// is for a pool whose peers are all busy, and a peer slower to arrive than the
/// grace is not one.
pub(crate) fn reclaim() -> Option<SendBlock> {
    let me = peek_carrier()?;
    if INJECTOR.looks_empty() || carrier_registry::a_peer_may_take() {
        return None;
    }
    let now = Monotonic::now();
    let mut queues = INJECTOR.queues.lock();
    // Nothing of this carrier's to take back: the scan below could not match.
    if queues.count_of(HandleOwner::Carrier(me)) == 0 {
        return None;
    }
    let position = queues
        .queue
        .iter()
        .position(|task| reclaimable(task, me, now))?;
    let task = INJECTOR.remove(&mut queues, position)?;
    carrier_registry::note_taken();
    Some(task.block)
}

/// Whether `me` may take `task` back at `now`: its own, and published at least
/// [`RECLAIM_AFTER`] ago.
fn reclaimable(task: &InjectedTask, me: CarrierId, now: Monotonic) -> bool {
    task.owner == HandleOwner::Carrier(me)
        && now.saturating_duration_since(task.published) >= RECLAIM_AFTER
}

/// What the queue has for one carrier.
struct Offer {
    /// Where the oldest task it may take is queued.
    position: usize,
    /// Who published that task.
    owner: HandleOwner,
    /// How many tasks it may take, that one included.
    takeable: usize,
}

impl Queues {
    /// What `me` may take, `None` when that is nothing.
    fn offer_to(&self, me: CarrierId) -> Option<Offer> {
        let others = self
            .queue
            .len()
            .saturating_sub(self.count_of(HandleOwner::Carrier(me)));
        // The count spares a scan that could only refuse.
        if others == 0 {
            return None;
        }
        let (position, owner) = takeable(&self.queue, me)?;
        Some(Offer {
            position,
            owner,
            takeable: others,
        })
    }
}

impl Offer {
    /// Whether `me` leaves the task to a less loaded peer.
    fn is_left_to_a_peer(&self, me: CarrierId) -> bool {
        carrier_registry::defers_to_peer(Backlog {
            owner: owning_carrier(self.owner).unwrap_or(me),
            takeable: self.takeable,
        })
    }
}

/// Take the next task this carrier may run, if there is one.
///
/// Only a carrier has an id to compare with a task's owner, so only a carrier
/// takes.
///
/// A carrier that defers wakes the peer it defers to, and one that leaves a
/// takeable task behind wakes a taker for it — both after the lock, since a
/// wake reads every carrier's row.
pub(crate) fn take() -> Option<InjectedTask> {
    take_from(&INJECTOR)
}

fn take_from(injector: &Injector) -> Option<InjectedTask> {
    let me = peek_carrier()?;
    if injector.looks_empty() {
        return None;
    }
    let mut queues = injector.queues.lock();
    let offer = queues.offer_to(me)?;
    if offer.is_left_to_a_peer(me) {
        drop(queues);
        carrier_registry::wake_a_taker(&skip_for(me, offer.owner));
        return None;
    }
    let taken = injector.remove(&mut queues, offer.position)?;
    carrier_registry::note_taken();
    let next_owner = takeable(&queues.queue, me).map(|(_, next_owner)| next_owner);
    drop(queues);
    if let Some(next_owner) = next_owner {
        carrier_registry::wake_a_taker(&skip_for(me, next_owner));
    }
    Some(taken)
}

/// Whether a task is waiting that this carrier should take — the last look an
/// idle carrier takes after marking itself waiting for work and before it
/// parks, so a publish either lands before this look or reads the mark and
/// wakes it.
///
/// A takeable task this carrier defers is answered `false`, with the peer it
/// defers to woken: the park that follows is this carrier's, and the task is
/// that peer's.
pub(crate) fn has_work_for_me() -> bool {
    let Some(me) = peek_carrier() else {
        return false;
    };
    let queues = INJECTOR.queues.lock();
    let Some(offer) = queues.offer_to(me) else {
        return false;
    };
    let left_to_a_peer = offer.is_left_to_a_peer(me);
    drop(queues);
    if left_to_a_peer {
        carrier_registry::wake_a_taker(&skip_for(me, offer.owner));
    }
    !left_to_a_peer
}

/// Give up a publish's claim on this carrier, which is about to run a task of
/// its own instead of looking at the queue, and wake another carrier for the
/// task the claim was for — see [`crate::carrier_deference`].
///
/// Free when there is no claim, which is every step but the first after a
/// claimed wake: the queue is looked at only to name the task's owner, which
/// the wake must skip.
pub(crate) fn pass_on_claim() {
    if !carrier_registry::give_up_claim() {
        return;
    }
    let Some(me) = peek_carrier() else {
        return;
    };
    let owner = takeable(&INJECTOR.queues.lock().queue, me).map(|(_, owner)| owner);
    if let Some(owner) = owner {
        carrier_registry::wake_a_taker(&skip_for(me, owner));
    }
}

/// Whether a peer may still take a task its owner published — the one input
/// besides time that decides whether [`reclaim`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeerMayTake {
    /// Some carrier other than the owner is waiting, starting, or on its way to
    /// the queue: the owner's reclaim is refused.
    Yes,
    /// None is: past the grace, the owner takes its task back.
    No,
}

/// How long this carrier may park before it must look at a task it published
/// again, `None` when it has none waiting on the injector.
///
/// A carrier parked anywhere has to wake by then: nothing notifies it when
/// [`RECLAIM_AFTER`] runs out, and a task no busy peer took
/// would otherwise wait for the park's own ceiling.
pub(crate) fn own_reclaim_in() -> Option<Duration> {
    let me = peek_carrier()?;
    if INJECTOR.looks_empty() {
        return None;
    }
    let queues = INJECTOR.queues.lock();
    // A carrier with nothing of its own here is owed no reclaim, and this is
    // the look every park takes: the count answers it without walking a queue
    // its own entries are not in.
    if queues.count_of(HandleOwner::Carrier(me)) == 0 {
        return None;
    }
    let due = reclaimable_in(&queues.queue, me, Monotonic::now())?;
    let peer = if carrier_registry::a_peer_may_take() {
        PeerMayTake::Yes
    } else {
        PeerMayTake::No
    };
    Some(reclaim_wait(due, peer))
}

/// The park a carrier may take before its own published task, reclaimable in
/// `due`, has to be looked at again.
///
/// While a peer may still take the task [`reclaim`] refuses, so a park cut to
/// a reclaim already due would spin. It waits one grace instead: the peer's
/// result ends the park sooner, and a peer that never comes is noticed a grace
/// later.
fn reclaim_wait(due: Duration, peer: PeerMayTake) -> Duration {
    match peer {
        PeerMayTake::Yes => due.max(RECLAIM_AFTER),
        PeerMayTake::No => due,
    }
}

fn reclaimable_in(
    queue: &VecDeque<InjectedTask>,
    me: CarrierId,
    now: Monotonic,
) -> Option<Duration> {
    queue
        .iter()
        .filter(|task| task.owner == HandleOwner::Carrier(me))
        .map(|task| RECLAIM_AFTER.saturating_sub(now.saturating_duration_since(task.published)))
        .min()
}

#[cfg(test)]
mod tests {
    use core::ptr;

    use crate::stack::block::{Stack, StackLayout};
    use crate::task::tcb::{TaskBody, TaskControlBlock, TaskIdentity};

    use super::*;

    extern "C" fn noop(_arg: *mut u8) -> i64 {
        0
    }

    /// A prepared task — never switched into, so it is safe to move and safe to
    /// drop without a carrier ever running it.
    fn a_block() -> Box<TaskControlBlock> {
        a_block_for(1)
    }

    /// [`a_block`] under `handle`.
    fn a_block_for(handle: i64) -> Box<TaskControlBlock> {
        TaskControlBlock::prepare(
            TaskIdentity::new("injected", handle),
            Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack"),
            TaskBody {
                entry: noop,
                arg: ptr::null_mut(),
            },
            crate::task_side::resume_into_task,
        )
        .expect("the platform prepares a task")
    }

    fn a_published_task(owner: CarrierId) -> InjectedTask {
        InjectedTask {
            owner: HandleOwner::Carrier(owner),
            // SAFETY: `a_block` is prepared and never switched into.
            block: unsafe { SendBlock::new(a_block()) },
            published: Monotonic::now(),
        }
    }

    /// An awaiter takes back exactly the task its handle names, and only while
    /// it is still queued: one a peer took first is not there to take.
    #[test]
    fn test_withdraw_from_takes_the_named_task_and_leaves_the_rest() {
        let injector = Injector::new();
        for handle in [11, 12] {
            let task = InjectedTask {
                owner: HandleOwner::Unbound,
                // SAFETY: `a_block_for` is prepared and never switched into.
                block: unsafe { SendBlock::new(a_block_for(handle)) },
                published: Monotonic::now(),
            };
            injector.push(&mut injector.queues.lock(), task);
        }
        let taken = withdraw_from(&injector, 12).expect("the queued task comes back");
        assert_eq!(taken.handle(), 12);
        assert_eq!(
            injector.queues.lock().queue.len(),
            1,
            "the other task stays queued"
        );
        assert!(
            withdraw_from(&injector, 12).is_none(),
            "a task no longer queued is not taken twice"
        );
    }

    #[test]
    fn test_takeable_refuses_the_carrier_that_owns_the_row() {
        let queue = VecDeque::from([a_published_task(CarrierId::new(3))]);
        assert_eq!(
            takeable(&queue, CarrierId::new(3)),
            None,
            "a carrier takes no task back from the injector it published to"
        );
        assert_eq!(
            takeable(&queue, CarrierId::new(4)),
            Some((0, HandleOwner::Carrier(CarrierId::new(3)))),
            "every other carrier takes it, and learns whose it is"
        );
    }

    /// A task a thread outside the pool published is every carrier's to take —
    /// none owns its row — and no carrier may reclaim it as its own.
    #[test]
    fn test_a_task_no_carrier_owns_is_takeable_by_all_and_reclaimable_by_none() {
        let mut task = a_published_task(CarrierId::new(0));
        task.owner = HandleOwner::Unbound;
        let later = task.published.saturating_add(RECLAIM_AFTER);
        assert!(!reclaimable(&task, CarrierId::new(0), later));
        let queue = VecDeque::from([task]);
        for me in [CarrierId::new(0), CarrierId::new(1)] {
            assert_eq!(takeable(&queue, me), Some((0, HandleOwner::Unbound)));
        }
        assert_eq!(
            skip_for(CarrierId::new(1), HandleOwner::Unbound),
            [CarrierId::new(1); 2]
        );
    }

    /// A reclaim refused because a peer may still take the task must not leave
    /// the owner a zero-length park: the park would return to the same refusal
    /// at once, and the owner would spin until the peer arrived. Once no peer
    /// may take it, the park ends exactly when the reclaim is due.
    #[test]
    fn test_reclaim_wait_parks_a_grace_while_a_peer_may_take() {
        assert_eq!(
            reclaim_wait(Duration::ZERO, PeerMayTake::Yes),
            RECLAIM_AFTER,
            "a refused reclaim already due must not cut the park to nothing"
        );
        assert_eq!(
            reclaim_wait(Duration::ZERO, PeerMayTake::No),
            Duration::ZERO
        );
        let half = RECLAIM_AFTER / 2;
        assert_eq!(reclaim_wait(half, PeerMayTake::No), half);
    }

    /// The length a take reads without the lock follows every change made
    /// under it, so an empty queue is skipped and a filled one is not.
    #[test]
    fn test_queued_follows_every_push_and_remove() {
        let injector = Injector::new();
        assert!(injector.looks_empty());
        injector.push(
            &mut injector.queues.lock(),
            a_published_task(CarrierId::new(0)),
        );
        injector.push(
            &mut injector.queues.lock(),
            a_published_task(CarrierId::new(1)),
        );
        assert!(!injector.looks_empty());
        assert!(injector.remove(&mut injector.queues.lock(), 0).is_some());
        assert!(!injector.looks_empty(), "one task is still queued");
        assert!(injector.remove(&mut injector.queues.lock(), 0).is_some());
        assert!(
            injector.looks_empty(),
            "the last removal empties the mirror"
        );
    }

    /// The per-owner counts follow the queue through every push and removal,
    /// including one that takes an entry out of the middle: a count that
    /// drifted would not lose a task, but it would send a look down the scan
    /// the count exists to skip — or, worse, skip a scan that had a match.
    #[test]
    fn test_the_owner_counts_follow_every_change() {
        let injector = Injector::new();
        for owner in [CarrierId::new(1), CarrierId::new(2), CarrierId::new(1)] {
            injector.push(&mut injector.queues.lock(), a_published_task(owner));
        }
        {
            let queues = injector.queues.lock();
            assert_eq!(queues.count_of(HandleOwner::Carrier(CarrierId::new(1))), 2);
            assert_eq!(queues.count_of(HandleOwner::Carrier(CarrierId::new(2))), 1);
            assert_eq!(queues.count_of(HandleOwner::Carrier(CarrierId::new(3))), 0);
            assert_eq!(queues.count_of(HandleOwner::Unbound), 0);
        }
        // The middle entry is the other owner's: its row leaves, and the
        // carrier with two entries keeps both.
        assert!(injector.remove(&mut injector.queues.lock(), 1).is_some());
        {
            let queues = injector.queues.lock();
            assert_eq!(queues.count_of(HandleOwner::Carrier(CarrierId::new(1))), 2);
            assert_eq!(queues.count_of(HandleOwner::Carrier(CarrierId::new(2))), 0);
        }
        assert!(injector.remove(&mut injector.queues.lock(), 1).is_some());
        let queues = injector.queues.lock();
        assert_eq!(queues.count_of(HandleOwner::Carrier(CarrierId::new(1))), 1);
        assert!(queues.owned.iter().all(|(_, count)| *count > 0));
        assert_eq!(
            queues.owned.iter().map(|(_, count)| count).sum::<usize>(),
            queues.queue.len(),
            "the counts are the queue's own partition"
        );
    }

    /// The door a frame that is not a carrier reaches — it drives the same loop
    /// from `await` — and what it must come away with. A queue of the test's
    /// own: the process-wide one is shared with tests that boot a real pool.
    #[test]
    fn test_take_hands_a_frame_that_is_not_a_carrier_nothing() {
        assert_eq!(peek_carrier(), None, "this thread is not a carrier");
        let injector = Injector::new();
        injector.push(
            &mut injector.queues.lock(),
            a_published_task(CarrierId::new(0)),
        );
        assert!(
            take_from(&injector).is_none(),
            "a taker with no carrier id cannot be told apart from the owner, \
             so it takes nothing and the task waits for a peer"
        );
        assert_eq!(
            injector.queues.lock().queue.len(),
            1,
            "the task is still queued"
        );
    }

    /// An owner takes back only its own task, and only once a peer has had its
    /// chance: before the grace no peer is known to be busy, and a task that is
    /// not the owner's is a peer's to take, never the owner's to reclaim.
    #[test]
    fn test_reclaimable_waits_out_the_grace_and_names_the_owner_only() {
        let task = a_published_task(CarrierId::new(2));
        let at_publish = task.published;
        assert!(!reclaimable(&task, CarrierId::new(2), at_publish));
        let later = at_publish.saturating_add(RECLAIM_AFTER);
        assert!(reclaimable(&task, CarrierId::new(2), later));
        assert!(
            !reclaimable(&task, CarrierId::new(5), later),
            "a carrier that does not own the task has no claim to take it back"
        );
    }
}
