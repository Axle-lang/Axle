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
use std::sync::{Arc, Mutex, OnceLock};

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

/// File `stream` and answer its handle, or `0` if the registry is poisoned
/// (a panic while it was held — the connection is dropped rather than
/// handed out under a lock nobody can trust).
pub(crate) fn register(stream: TlsStream) -> i64 {
    let Ok(mut map) = registry().lock() else {
        return 0;
    };
    let id = next_id();
    map.insert(id, Arc::new(Mutex::new(stream)));
    id
}

/// Run `f` against the stream `handle` names. `None` when no such stream
/// is filed — which the caller reports rather than treating as an empty
/// read, since the two mean opposite things.
///
/// The map's lock is released before `f` runs: `f` blocks on a socket, and
/// holding the registry across that would serialise every connection in the
/// process behind the slowest one. Two calls on the *same* handle still take
/// their turn, which is correct — they share one rustls session.
pub(crate) fn with<F>(handle: i64, f: F) -> Option<Result<usize, String>>
where
    F: FnOnce(&mut TlsStream) -> Result<usize, String>,
{
    let stream = {
        let map = registry().lock().ok()?;
        Arc::clone(map.get(&handle)?)
    };
    let mut guard = stream.lock().ok()?;
    Some(f(&mut guard))
}

/// Drop the stream `handle` names. Releasing an unknown handle is not an
/// error: a close after a failed connect is the ordinary shape.
pub(crate) fn release(handle: i64) {
    if let Ok(mut map) = registry().lock() {
        map.remove(&handle);
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn test_an_unknown_handle_is_not_a_stream() {
        assert!(with(i64::MAX, |_| Ok(0)).is_none());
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
    /// two-thread timing test is not.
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
            assert!(
                registry().try_lock().is_ok(),
                "the registry is still locked while a stream is being worked"
            );
            Ok(0)
        });
        assert!(seen.is_some(), "the handle was filed, so it must be found");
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
