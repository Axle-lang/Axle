//! Which keys are armed on which descriptor — the index behind this thread's
//! event-queue registrations.
//!
//! The queue registers one *descriptor* at a time, and the operating system
//! reports a ready one by the single word of user data that registration
//! carries. That word has to resolve back to the waiters it stands for, and
//! every key armed on the descriptor has to resolve to it: [`ArmedWaiters`]
//! holds the two directions, the word itself, and the direction each key asked
//! to be woken for.
//!
//! A descriptor carries a **set** of waiters, not one: several futures may
//! await one handle, and they need not await the same thing of it — a
//! `readAsync` and a `writeAsync` share a connection. So the registration is
//! one interest per descriptor, the **union** of its keys' directions
//! ([`Interest`]), and it comes down only with its **last** key. Readiness is
//! the only thing that ever attempts a pending IO future again, so a waiter no
//! event names is one no round can advance; and a key that leaves takes its
//! direction with it, because an interest left widened keeps naming a
//! descriptor that is permanently ready. The word outlives its own waiter for
//! the same reason: a ready event names that key and nothing else, so it must
//! keep resolving to the descriptor while any sibling is still armed.
//!
//! Entry: a registration in that shape. Exit: every answer is total — `None` /
//! `false` means one thing everywhere, the descriptor holds no such waiter, and
//! the caller answers it by leaving the platform alone. One writer: the entry
//! points in `queue`, the single-mutator access a thread-local slot needs.

use std::collections::HashMap;

use crate::ids::{ReadyKey, SocketHandle};

/// One key armed on a descriptor, with the direction it asked to be woken for.
/// The two travel together: the descriptor's interest is their union.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waiter {
    pub(crate) key: ReadyKey,
    pub(crate) direction: Direction,
}

/// Which way one waiter waits on its descriptor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Direction {
    /// Waiting for the descriptor to be readable — an accept, a receive.
    Read,
    /// Waiting for it to be writable — a connect, a send.
    Write,
}

impl Direction {
    /// The direction the C boundary's `writable` flag names: non-zero is a
    /// write.
    pub(crate) fn of_writable(writable: i32) -> Direction {
        if writable != 0 {
            Direction::Write
        } else {
            Direction::Read
        }
    }
}

/// The directions the keys armed on one descriptor ask for — the union its
/// single registration has to cover. Three states, because a reader and a
/// writer on one descriptor must both be watched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Interest {
    /// Only readers are armed.
    Read,
    /// Only writers are armed.
    Write,
    /// Readers and writers are both armed.
    Both,
}

impl Interest {
    /// The union of the directions `waiters` ask for. The empty set answers
    /// `Read`: `word` exists only while the descriptor holds a key, so no caller
    /// reaches it, and a direction watching nothing cannot fire.
    fn of(waiters: &[Waiter]) -> Interest {
        let writes = waiters
            .iter()
            .any(|waiter| waiter.direction == Direction::Write);
        let reads = waiters
            .iter()
            .any(|waiter| waiter.direction == Direction::Read);
        match (reads, writes) {
            (true, true) => Interest::Both,
            (false, true) => Interest::Write,
            _ => Interest::Read,
        }
    }
}

/// What a descriptor's registration is left holding once one of its keys is
/// released — see [`ArmedWaiters::close_key`].
pub(crate) enum AfterRemove {
    /// Other keys remain armed, so the descriptor stays registered — asking
    /// for `interest` now, and named to the kernel by `word`.
    Siblings { word: ReadyKey, interest: Interest },
    /// That was the last key: the descriptor is no longer registered.
    Last,
}

/// What joining `key` to `socket` left the caller owing the platform — see
/// [`ArmedWaiters::add`].
pub(crate) enum Join {
    /// The descriptor holds no registration. The caller opens one.
    Unregistered,
    /// The set holds `key` and its interest is unchanged: the platform is
    /// already watching what the newcomer needs.
    Added,
    /// The set holds `key` and asks for more than it did: the registration's
    /// interest must become `(word, interest)`.
    Widened { word: ReadyKey, interest: Interest },
    /// `key` names a future armed on another descriptor. One key names one
    /// pending future, so this one is refused rather than re-pointed.
    Refused,
}

/// The waiters behind this thread's registrations, in both directions: the OS
/// queue reports a descriptor by its one word of user data, so a key resolves
/// to a descriptor here, and the descriptor to every key armed on it.
pub(crate) struct ArmedWaiters {
    /// Descriptor → the keys armed on it and the direction each asked for.
    by_socket: HashMap<SocketHandle, Vec<Waiter>>,
    /// Key → descriptor, kept in step with `by_socket` by every writer below;
    /// the pair is what makes the user-data word resolvable back to waiters.
    by_key: HashMap<ReadyKey, SocketHandle>,
    /// Descriptor → the key its registration's user-data word spells. Not the
    /// set's first: the opener may settle while a sibling keeps the
    /// registration alive. Only the last key takes it away.
    word: HashMap<SocketHandle, ReadyKey>,
}

impl ArmedWaiters {
    /// An empty index — no descriptor registered, so no key resolves.
    pub(crate) fn new() -> Self {
        Self {
            by_socket: HashMap::new(),
            by_key: HashMap::new(),
            word: HashMap::new(),
        }
    }

    /// Record `key` as the opener of `socket`'s registration, with the
    /// direction it asked for, and answer whether it was recorded. A key the
    /// index already knows is refused rather than re-pointed: one key names one
    /// pending future, and a second descriptor claiming it would have an event
    /// name a future that parks elsewhere. A descriptor already registered is
    /// refused for the same reason: replacing its set would orphan the keys in it.
    pub(crate) fn open(
        &mut self,
        socket: SocketHandle,
        key: ReadyKey,
        direction: Direction,
    ) -> bool {
        if self.by_key.contains_key(&key) || self.by_socket.contains_key(&socket) {
            return false;
        }
        self.by_socket
            .insert(socket, vec![Waiter { key, direction }]);
        self.by_key.insert(key, socket);
        self.word.insert(socket, key);
        true
    }

    /// Add `key`, asking for `direction`, to the set armed on `socket`, and answer
    /// what that leaves the platform owing. A descriptor the index does not
    /// hold answers [`Join::Unregistered`], a key already armed elsewhere
    /// [`Join::Refused`]: the same key armed twice on one descriptor is one
    /// waiter, and a second entry would have one ready event hand it to the
    /// caller twice.
    pub(crate) fn add(
        &mut self,
        socket: SocketHandle,
        key: ReadyKey,
        direction: Direction,
    ) -> Join {
        if !self.by_socket.contains_key(&socket) {
            return Join::Unregistered;
        }
        if self.by_key.contains_key(&key) {
            return if self
                .by_socket
                .get(&socket)
                .is_some_and(|waiters| waiters.iter().any(|waiter| waiter.key == key))
            {
                Join::Added
            } else {
                Join::Refused
            };
        }
        let before = self.interest_of(socket);
        if let Some(waiters) = self.by_socket.get_mut(&socket) {
            waiters.push(Waiter { key, direction });
        }
        self.by_key.insert(key, socket);
        match (before, self.interest_of(socket)) {
            // A direction no key of the set asked for: the interest widens.
            (Some((_, before)), Some((word, interest))) if interest != before => {
                Join::Widened { word, interest }
            }
            _ => Join::Added,
        }
    }

    /// Answer the word `socket`'s registration must carry when `key` re-arms it,
    /// with the directions the set asks for.
    ///
    /// The word comes from the descriptor's own entry, not from `key`, so a
    /// re-arm by one of several waiters does not move the descriptor's identity.
    ///
    /// A key the set does not hold is refused with `None`, like an unregistered
    /// descriptor: fitting a stranger would evict a live waiter's wake.
    pub(crate) fn rekey(
        &self,
        socket: SocketHandle,
        key: ReadyKey,
    ) -> Option<(ReadyKey, Interest)> {
        let word = *self.word.get(&socket)?;
        let waiters = self.by_socket.get(&socket)?;
        if !waiters.iter().any(|waiter| waiter.key == key) {
            return None;
        }
        Some((word, Interest::of(waiters)))
    }

    /// Drop `socket`'s whole registration — every key armed on it — and answer
    /// those keys in arm order, for the caller to settle. Empty means no
    /// registration was held.
    pub(crate) fn close(&mut self, socket: SocketHandle) -> Vec<ReadyKey> {
        let Some(waiters) = self.by_socket.remove(&socket) else {
            return Vec::new();
        };
        for waiter in &waiters {
            self.by_key.remove(&waiter.key);
        }
        if let Some(word) = self.word.remove(&socket) {
            self.by_key.remove(&word);
        }
        waiters.into_iter().map(|waiter| waiter.key).collect()
    }

    /// How many keys are armed on `socket` — the count a caller sizes its
    /// hand-back buffer from before [`close`] empties the set.
    ///
    /// [`close`]: ArmedWaiters::close
    pub(crate) fn armed_on(&self, socket: SocketHandle) -> usize {
        self.by_socket.get(&socket).map_or(0, Vec::len)
    }

    /// Whether this index still resolves `key` — its own waiter, or the word
    /// the descriptor's registration is named by, which stays behind while a
    /// sibling keeps that descriptor alive.
    pub(crate) fn is_armed(&self, key: ReadyKey) -> bool {
        self.by_key.contains_key(&key)
    }

    /// The word `socket`'s registration is named by, and the directions its
    /// keys ask for. `None` means the descriptor is not registered. One query,
    /// so an interest is never paired with another registration's word.
    pub(crate) fn interest_of(&self, socket: SocketHandle) -> Option<(ReadyKey, Interest)> {
        let word = *self.word.get(&socket)?;
        let waiters = self.by_socket.get(&socket)?;
        Some((word, Interest::of(waiters)))
    }

    /// Drop `key` from the set armed on `socket`, and answer what the
    /// descriptor's registration is left holding.
    ///
    /// Only the last key takes the registration down. `None` is "the descriptor
    /// holds no such key", as [`close`] answers, and the caller touches neither.
    ///
    /// The word stays behind its own waiter while a sibling is armed; any other
    /// key leaves no trace. The interest answered is what is **left**.
    ///
    /// [`close`]: ArmedWaiters::close
    pub(crate) fn close_key(&mut self, socket: SocketHandle, key: ReadyKey) -> Option<AfterRemove> {
        let word = *self.word.get(&socket)?;
        let at = self
            .by_socket
            .get(&socket)?
            .iter()
            .position(|waiter| waiter.key == key)?;
        let waiters = self.by_socket.get_mut(&socket)?;
        waiters.remove(at);
        let empty = waiters.is_empty();
        if key != word {
            self.by_key.remove(&key);
        }
        if !empty {
            let interest = Interest::of(self.by_socket.get(&socket)?);
            return Some(AfterRemove::Siblings { word, interest });
        }
        self.by_socket.remove(&socket);
        self.by_key.remove(&word);
        self.word.remove(&socket);
        Some(AfterRemove::Last)
    }

    /// Every key armed on the descriptor a ready event names, walked in place.
    pub(crate) fn waiters_of(&self, key: ReadyKey) -> impl Iterator<Item = ReadyKey> + '_ {
        self.by_key
            .get(&key)
            .and_then(|socket| self.by_socket.get(socket))
            .into_iter()
            .flatten()
            .map(|waiter| waiter.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOCKET: SocketHandle = SocketHandle(40);
    const FIRST: ReadyKey = ReadyKey(1);
    const SECOND: ReadyKey = ReadyKey(2);
    const STRANGER: ReadyKey = ReadyKey(3);

    /// A key the set does not hold is refused, and the refusal evicts nobody:
    /// the word's waiter and its sibling keep their place in the registration.
    #[test]
    fn test_rekey_a_stranger_key_is_refused_and_evicts_nobody() {
        let mut w = ArmedWaiters::new();
        assert!(w.open(SOCKET, FIRST, Direction::Read));
        assert!(matches!(
            w.add(SOCKET, SECOND, Direction::Write),
            Join::Widened { .. }
        ));
        assert!(w.rekey(SOCKET, STRANGER).is_none());
        assert!(w.is_armed(FIRST), "the word's waiter was evicted");
        assert!(w.is_armed(SECOND), "the sibling lost its wake");
        assert!(!w.is_armed(STRANGER), "the stranger key was indexed");
        assert_eq!(w.waiters_of(FIRST).collect::<Vec<_>>(), vec![FIRST, SECOND]);
    }

    /// A key the set holds keeps the word as the descriptor's identity and
    /// answers the union of the set's directions.
    #[test]
    fn test_rekey_a_held_key_keeps_the_word() {
        let mut w = ArmedWaiters::new();
        assert!(w.open(SOCKET, FIRST, Direction::Read));
        assert!(matches!(
            w.add(SOCKET, SECOND, Direction::Read),
            Join::Added
        ));
        let (word, interest) = w
            .rekey(SOCKET, SECOND)
            .expect("the descriptor is registered and holds the key");
        assert_eq!(word, FIRST);
        assert_eq!(interest, Interest::Read);
    }

    /// A second opener of a registered descriptor is refused and leaves the
    /// first set intact.
    #[test]
    fn test_open_a_registered_descriptor_is_refused_and_keeps_its_set() {
        let mut w = ArmedWaiters::new();
        assert!(w.open(SOCKET, FIRST, Direction::Read));
        assert!(!w.open(SOCKET, SECOND, Direction::Write));
        assert!(!w.is_armed(SECOND), "the refused opener was indexed");
        assert_eq!(w.waiters_of(FIRST).collect::<Vec<_>>(), vec![FIRST]);
    }

    /// An unregistered descriptor refuses a re-arm.
    #[test]
    fn test_rekey_an_unregistered_descriptor_is_refused() {
        let w = ArmedWaiters::new();
        assert!(w.rekey(SOCKET, FIRST).is_none());
    }
}
