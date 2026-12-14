//! Handle registry — an `i64` the Axle side carries, a `TlsStream` here.
//!
//! Its own registry rather than `axle_stdlib`'s: this crate owns its
//! connections end to end, and a shared registry would be a dependency
//! edge in the wrong direction (`axle_stdlib` is the consumer).
//!
//! Ids start at 1 so `0` is free to mean "no connection", which is what
//! every failing entry point answers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::stream::TlsStream;

/// Global rather than thread-local: a connection opened on one thread and
/// read on another is what `spawn`ing an exchange does, and the Axle side
/// is free to do it.
///
/// Two locks, not one. The map's lock is held only while a handle is looked
/// up; the stream's own lock is what a read or a write is taken under. A
/// single lock over both would be held across the blocking socket call
/// inside it, so every TLS connection in the process would take its turn —
/// and `HttpClient::getAsync` exists to run exchanges at the same time. One
/// slow server would stall every other fetch until its timeout, which reads
/// at the call site as the network being down.
type Registry = Mutex<HashMap<i64, Arc<Mutex<TlsStream>>>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> i64 {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Why a handle could not be worked, so a caller does not report a broken
/// connection as a mistyped handle.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    /// No stream is filed under the handle.
    Unknown,
    /// A panic while the stream's own lock was held: its rustls session is
    /// in an unknown state and is not worked again.
    Poisoned,
}

impl Unavailable {
    /// The text parked for the Axle side, prefixed by the operation.
    pub(crate) fn describe(&self, operation: &str) -> String {
        match self {
            Unavailable::Unknown => format!("{operation}: unknown handle"),
            Unavailable::Poisoned => {
                format!("{operation}: connection poisoned by an earlier panic")
            }
        }
    }
}

/// The map's lock, recovered when poisoned: the `HashMap` behind it holds
/// whole entries only (an insert or a remove is one step), so it stays valid,
/// and refusing it would strand every live connection's socket.
fn lock_registry() -> MutexGuard<'static, HashMap<i64, Arc<Mutex<TlsStream>>>> {
    registry().lock().unwrap_or_else(PoisonError::into_inner)
}

/// File `stream` and answer its handle, never `0`.
pub(crate) fn register(stream: TlsStream) -> i64 {
    let id = next_id();
    lock_registry().insert(id, Arc::new(Mutex::new(stream)));
    id
}

/// Run `f` against the stream `handle` names. [`Unavailable`] when it cannot
/// be worked, which the caller reports rather than treating as an empty read,
/// since the two mean opposite things.
///
/// The map's lock is released before `f` runs: `f` blocks on a socket, and
/// holding the registry across that would serialise every connection in the
/// process behind the slowest one. Two calls on the *same* handle still take
/// their turn, which is correct — they share one rustls session.
pub(crate) fn with<F>(handle: i64, f: F) -> Result<Result<usize, String>, Unavailable>
where
    F: FnOnce(&mut TlsStream) -> Result<usize, String>,
{
    let stream = {
        let map = lock_registry();
        Arc::clone(map.get(&handle).ok_or(Unavailable::Unknown)?)
    };

    let mut guard = stream.lock().map_err(|_| Unavailable::Poisoned)?;
    Ok(f(&mut guard))
}

/// Drop the stream `handle` names. Releasing an unknown handle is not an
/// error: a close after a failed connect is the ordinary shape.
pub(crate) fn release(handle: i64) {
    lock_registry().remove(&handle);
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::TryLockError;

    use super::*;

    /// How many times a test asks for the registry before calling it held:
    /// far more than a neighbouring test's insertion lasts.
    const REGISTRY_ATTEMPTS: u32 = 10_000;

    #[test]
    fn test_an_unknown_handle_is_not_a_stream() {
        assert_eq!(with(i64::MAX, |_| Ok(0)).unwrap_err(), Unavailable::Unknown);
    }

    /// A panic while the map is held must neither hand out handle `0` nor
    /// keep `release` from dropping the stream.
    #[test]
    fn test_a_poisoned_registry_still_registers_and_releases() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();
        let poisoner = std::thread::spawn(|| {
            let _held = registry().lock();
            panic!("poison the registry");
        });
        assert!(poisoner.join().is_err());
        assert!(registry().is_poisoned());

        let handle = register(
            TlsStream::connect("127.0.0.1", i32::from(port), 500).expect("lazy handshake connects"),
        );
        assert_ne!(
            handle, 0,
            "a poisoned registry must not answer the failure handle"
        );
        assert!(with(handle, |_| Ok(0)).is_ok());
        release(handle);
        assert_eq!(with(handle, |_| Ok(0)).unwrap_err(), Unavailable::Unknown);
    }

    #[test]
    fn test_releasing_an_unknown_handle_is_not_an_error() {
        release(i64::MAX - 1);
    }

    /// The registry's lock is not held while a stream's work runs.
    ///
    /// The property, not the timing: `f` blocks on a socket, so a registry
    /// still locked around it would make every TLS connection in the process
    /// queue behind the slowest one — and `HttpClient::getAsync` spawns
    /// exchanges precisely so they overlap. Asserted by asking whether the
    /// registry can be taken from inside `f`, which is deterministic where a
    /// two-thread timing test is not. The question is asked several times:
    /// the registry is the process's, so a neighbouring test may hold it for
    /// the length of one insertion, where a lock kept around `f` never frees.
    ///
    /// The handshake is lazy, so a plain loopback listener is a peer enough
    /// to register a stream against.
    #[test]
    fn test_the_registry_lock_is_released_before_a_stream_is_worked() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();
        let handle = register(
            TlsStream::connect("127.0.0.1", i32::from(port), 500).expect("lazy handshake connects"),
        );
        assert_ne!(handle, 0, "a poisoned registry would answer 0");

        let seen = with(handle, |_| {
            let free = (0..REGISTRY_ATTEMPTS).any(|_| {
                let free = !matches!(registry().try_lock(), Err(TryLockError::WouldBlock));
                if !free {
                    std::thread::yield_now();
                }
                free
            });
            assert!(
                free,
                "the registry is still locked while a stream is being worked"
            );
            Ok(0)
        });
        assert!(seen.is_ok(), "the handle was filed, so it must be found");
        release(handle);
    }

    #[test]
    fn test_ids_are_never_zero() {
        // `0` is the failure answer of every entry point, so it must not
        // also be a live handle.
        for _ in 0..8 {
            assert_ne!(next_id(), 0);
        }
    }
}
