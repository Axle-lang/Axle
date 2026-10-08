//! A socket closed while IO futures are parked on it, from any thread.
//!
//! # Pipeline role
//!
//! A pending IO future lives in the task table of the carrier that armed it,
//! and its key on that carrier's event queue: only that carrier can drop the
//! registration and only that carrier can settle the future. A `close()` runs
//! wherever the program calls it — a sibling task on another carrier — so it
//! does neither itself. It posts the socket to every event-loop thread's
//! [`Mailbox`]; each thread, the next time it waits, takes the keys it armed on
//! that socket, drops the registration from its own queue and hands those keys
//! to its round as ready. The round attempts each future, and the future —
//! finding its socket closed — settles with the raise its awaiter catches.
//!
//! Which keys a thread armed on a socket is kept here, per thread, at the doors
//! that change it ([`super::arm`], [`super::disarm_key`], the descriptor-level
//! releases): the reactor answers a descriptor's keys only once it has dropped
//! the registration on its own, and here it has not.
//!
//! # Entry / exit invariants
//!
//! Entry: a key is noted only once the queue watches it, so every key held
//! here is one the reactor holds too. Exit: a socket taken from the mailbox
//! leaves this thread's index whole, with its registration dropped from the
//! queue, and every key it held is answered exactly once.
//!
//! # A close that comes before the thread has a mailbox
//!
//! A mailbox is minted at a thread's first watched arm, so a close posted just
//! before it — a sibling closing the socket while this thread is between the
//! future's last look at the socket and its arm — finds no mailbox to post to,
//! and the future parks on a readiness a closed socket never reports. A close
//! therefore also leaves a **closed mark** on the socket, kept process-wide
//! until its last owner retires the descriptor ([`purge_retired`]). The two
//! sides meet under the [`REGISTRY`] lock: a close marks the socket and reads
//! the mailboxes in one critical section, a new mailbox registers and reads the
//! marks in one, so whichever comes second sees the other — the close posts to
//! the mailbox, or the mailbox posts the mark to itself. A thread whose mailbox
//! already existed needs no such look: between a future's last look at its
//! socket and its arm the thread never waits, so a post made in that window is
//! still in the mailbox when the key it must name is noted.
//!
//! # A post names a descriptor, not a number
//!
//! The mailbox carries the socket's number, and the operating system hands a
//! closed number to the next open. A post still sitting in a busy thread's
//! mailbox when that happens would, at its next wait, drop the registration of
//! the healthy socket that took the number and hand its keys back as closed.
//! [`purge_retired`] is what closes that window: the stdlib's last owner of a
//! descriptor runs it before the `close(2)` that frees the number, and it
//! deletes every post still naming it, and its closed mark. Nothing is lost by
//! the purge — a parked IO future holds its own share of the socket, so the
//! last owner's drop runs only once no thread has a key left on the descriptor
//! — and a post about the next socket on that number is made by a `close()` of
//! *that* socket, so it cannot predate the purge.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::collections::HashMap;
use std::sync::{Arc, Weak};

use crate::hash::FxBuildHasher;
use crate::lazy_slot::LazySlot;
use crate::sync::Mutex;

use super::ReactorNotifier;

/// The keys this thread armed, by the socket they are armed on.
type KeysBySocket = HashMap<i64, Vec<i64>, FxBuildHasher>;

thread_local! {
    /// Every key this thread's queue watches, by socket. In a [`LazySlot`] for
    /// the reason every per-thread cache here uses one: a `thread_local!` with
    /// drop glue keeps a TLS teardown callback in every binary.
    static ARMED: LazySlot<KeysBySocket> = const { LazySlot::new() };
    /// This thread's mailbox, minted at its first watched arm — the queue
    /// exists from then on, and a notifier can name it.
    static MAILBOX: LazySlot<Arc<Mailbox>> = const { LazySlot::new() };
}

/// Every event-loop thread's mailbox, and every socket closed while shared
/// that its last owner has not yet retired — under one lock, which is what
/// lets a close and a new mailbox each see the other (see the module header).
struct Registry {
    /// A close does not know which threads armed its socket, so it posts to
    /// all of them; a thread that armed nothing on it finds no keys and drops
    /// the notice.
    ///
    /// Weak, so a thread's teardown — which drops its own `Arc` — is what
    /// retires its entry; dead entries are swept at the next registration.
    mailboxes: Vec<Weak<Mailbox>>,
    /// The closed marks: sockets posted as closed, until their last owner
    /// releases the descriptor.
    closed: Vec<i64>,
}

impl Registry {
    /// Every mailbox whose thread is still alive.
    fn live_mailboxes(&self) -> Vec<Arc<Mailbox>> {
        self.mailboxes.iter().filter_map(Weak::upgrade).collect()
    }
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    mailboxes: Vec::new(),
    closed: Vec::new(),
});

/// How many posts sit in every mailbox together, so [`purge_retired`] — run on
/// every socket's last drop — skips the walk when nothing is posted anywhere.
///
/// Relaxed is enough for that skip. The post a purge must find was made by a
/// `close()` holding a share of the socket, and the purge runs on the drop of
/// the last share, so the post's increment happens before the purge's load
/// through the share count's own release and acquire. Every decrement in
/// between belongs to a post some thread removed, whose increment came first,
/// so the load cannot read zero while that post is still pending.
static POSTS_PENDING: AtomicUsize = AtomicUsize::new(0);

/// How many closed marks [`REGISTRY`] holds, so [`purge_retired`] skips the
/// lock when there are none — the common drop. Relaxed, for the reason
/// [`POSTS_PENDING`] is: the mark a purge must remove was made by a close
/// holding a share of the socket the purge's drop is the last of.
static CLOSED_PENDING: AtomicUsize = AtomicUsize::new(0);

/// Where a close reaches one event-loop thread.
struct Mailbox {
    /// Sockets closed since this thread last looked.
    abandoned: Mutex<Vec<i64>>,
    /// Whether `abandoned` holds anything. Written only under its lock, so it
    /// matches the list at every unlock, and read without it by every wait.
    has_posts: AtomicBool,
    /// Ends the thread's current wait on its queue, or the next one.
    notifier: ReactorNotifier,
}

impl Mailbox {
    /// Add `socket` to what this thread finds at its next look.
    fn post(&self, socket: i64) {
        let mut posted = self.abandoned.lock();
        posted.push(socket);
        POSTS_PENDING.fetch_add(1, Ordering::Relaxed);
        self.has_posts.store(true, Ordering::Relaxed);
    }

    /// Every socket posted since the last look, taken off the mailbox.
    ///
    /// The flag is read before the lock because every wait of the thread asks
    /// and almost every answer is "nothing". A relaxed read cannot lose a post:
    /// the poster sets the flag before it notifies, a read that misses it is
    /// followed by a wait that notify ends, and the queue's own wake carries
    /// the ordering the next read needs. The list itself is read under the lock.
    fn take_posted(&self) -> Vec<i64> {
        if !self.has_posts.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let mut posted = self.abandoned.lock();
        self.has_posts.store(false, Ordering::Relaxed);
        POSTS_PENDING.fetch_sub(posted.len(), Ordering::Relaxed);
        core::mem::take(&mut *posted)
    }

    /// Delete every post naming `socket`.
    fn purge(&self, socket: i64) {
        let mut posted = self.abandoned.lock();
        let before = posted.len();
        posted.retain(|held| *held != socket);
        POSTS_PENDING.fetch_sub(before.saturating_sub(posted.len()), Ordering::Relaxed);
        self.has_posts.store(!posted.is_empty(), Ordering::Relaxed);
    }
}

impl Drop for Mailbox {
    /// The posts a torn-down thread never took leave the pending count with it.
    fn drop(&mut self) {
        let left = self.abandoned.get_mut().len();
        POSTS_PENDING.fetch_sub(left, Ordering::Relaxed);
    }
}

/// Note `key`, which the queue now watches on `socket`.
pub(super) fn note_armed(key: i64, socket: i64) {
    ARMED.with(|slot| {
        slot.with(KeysBySocket::default, |armed| {
            let keys = armed.entry(socket).or_default();
            if !keys.contains(&key) {
                keys.push(key);
            }
        })
    });
    ensure_mailbox();
}

/// Forget `key`, which left `socket`'s registration.
pub(super) fn note_key_released(key: i64, socket: i64) {
    ARMED.with(|slot| {
        slot.with_existing(|armed| {
            if let Some(keys) = armed.get_mut(&socket) {
                keys.retain(|held| *held != key);
                if keys.is_empty() {
                    armed.remove(&socket);
                }
            }
        })
    });
}

/// Forget every key on `socket`, whose registration left the queue whole, and
/// answer them.
pub(super) fn note_socket_released(socket: i64) -> Vec<i64> {
    ARMED
        .with(|slot| slot.with_existing(|armed| armed.remove(&socket)))
        .flatten()
        .unwrap_or_default()
}

/// Mark `socket` closed, post it to every event-loop thread and end each one's
/// wait. The mark and the read of the mailboxes are one critical section — see
/// the module header.
pub(super) fn post_abandoned(socket: i64) {
    let mailboxes = {
        let mut registry = REGISTRY.lock();
        if !registry.closed.contains(&socket) {
            registry.closed.push(socket);
            CLOSED_PENDING.fetch_add(1, Ordering::Relaxed);
        }
        registry.live_mailboxes()
    };
    for mailbox in mailboxes {
        mailbox.post(socket);
        mailbox.notifier.notify();
    }
}

/// Retire `socket`, whose descriptor its last owner is about to close: delete
/// its closed mark and every post still naming it — see the module header for
/// why the number must not carry either across to the next socket that takes
/// it.
pub(super) fn purge_retired(socket: i64) {
    if CLOSED_PENDING.load(Ordering::Relaxed) != 0 {
        let mut registry = REGISTRY.lock();
        let before = registry.closed.len();
        registry.closed.retain(|marked| *marked != socket);
        CLOSED_PENDING.fetch_sub(
            before.saturating_sub(registry.closed.len()),
            Ordering::Relaxed,
        );
    }
    if POSTS_PENDING.load(Ordering::Relaxed) == 0 {
        return;
    }
    for mailbox in live_mailboxes() {
        mailbox.purge(socket);
    }
}

/// Every mailbox whose thread is still alive, held outside the registry lock so
/// no mailbox lock is taken under it.
fn live_mailboxes() -> Vec<Arc<Mailbox>> {
    REGISTRY.lock().live_mailboxes()
}

/// The keys this thread armed on every socket posted to it since it last
/// looked, with each such socket's registration dropped through `release`.
pub(super) fn take_abandoned_keys(release: impl Fn(i64)) -> Vec<i64> {
    let sockets = MAILBOX
        .with(|slot| slot.with_existing(|mailbox| mailbox.take_posted()))
        .unwrap_or_default();
    let mut keys = Vec::new();
    for socket in sockets {
        let held = note_socket_released(socket);
        if !held.is_empty() {
            release(socket);
            keys.extend(held);
        }
    }
    keys
}

/// Give this thread's mailbox a place in [`REGISTRY`], once — and post to it
/// every socket this thread has keys on that a close marked before the
/// mailbox could receive the post (see the module header).
///
/// The self-post needs no notify: it is this thread's own next wait that takes
/// it, and that wait reads the mailbox before it blocks.
fn ensure_mailbox() {
    MAILBOX.with(|slot| {
        if slot.with_existing(|_| ()).is_some() {
            return;
        }
        // No queue is no notifier, and nothing to wake: the arm that called
        // this was watched, so the next one mints the mailbox instead.
        let Some(notifier) = ReactorNotifier::current() else {
            return;
        };
        let mailbox = Arc::new(Mailbox {
            abandoned: Mutex::new(Vec::new()),
            has_posts: AtomicBool::new(false),
            notifier,
        });
        let armed_on = armed_sockets();
        let missed: Vec<i64> = {
            let mut registry = REGISTRY.lock();
            registry.mailboxes.retain(|entry| entry.strong_count() > 0);
            registry.mailboxes.push(Arc::downgrade(&mailbox));
            armed_on
                .into_iter()
                .filter(|socket| registry.closed.contains(socket))
                .collect()
        };
        for socket in missed {
            mailbox.post(socket);
        }
        slot.with(move || mailbox, |_| ());
    });
}

/// Every socket this thread has a key armed on.
fn armed_sockets() -> Vec<i64> {
    ARMED
        .with(|slot| slot.with_existing(|armed| armed.keys().copied().collect::<Vec<i64>>()))
        .unwrap_or_default()
}

/// Release this thread's index and mailbox. Called with the queue's own
/// teardown: a mailbox kept past it would name a queue a later one replaced.
pub(super) fn teardown() {
    ARMED.with(|slot| slot.clear());
    MAILBOX.with(|slot| slot.clear());
}
