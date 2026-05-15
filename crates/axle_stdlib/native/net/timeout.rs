//! Shared timeout helpers for the net group.
//!
//! `std::net::ToSocketAddrs::to_socket_addrs` invokes the OS
//! resolver synchronously with no time bound — a malicious or
//! mis-configured DNS server can hang the calling thread forever.
//! The functions here wrap the lookup in a worker thread + bounded
//! `recv_timeout` so every net entry point either returns within
//! the deadline or raises a clean `IOException`. The worker thread
//! is leaked on timeout (the OS resolver keeps running until it
//! eventually fails or succeeds, then the `send` is dropped); this
//! is the standard trade-off — stdlib has no way to cancel a
//! blocking syscall mid-flight without unsafe OS-specific kills.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Default deadline for any net-stdlib resolver / connect.
pub const DEFAULT_NET_TIMEOUT_SECS: u64 = 30;

/// Resolve `target` (`"host:port"` shape) into one or more
/// `SocketAddr`s, with a hard deadline. Returns a `TimedOut`
/// `io::Error` when the deadline elapses.
pub fn resolve_with_timeout(target: &str, timeout: Duration) -> io::Result<Vec<SocketAddr>> {
    let owned = target.to_string();
    let (tx, rx) = mpsc::channel();
    // Worker is detached — see module comment for the trade-off.
    thread::spawn(move || {
        let result = owned.to_socket_addrs().map(|i| i.collect::<Vec<_>>());
        let _ = tx.send(result);
    });
    match rx.recv_timeout(timeout) {
        Ok(Ok(addrs)) => Ok(addrs),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "DNS resolution timed out",
        )),
    }
}

/// Convenience: resolve `host` (no port) using the dummy `:0`
/// trick `to_socket_addrs` requires, then return the IP-only
/// addrs.
pub fn resolve_host_with_timeout(host: &str, timeout: Duration) -> io::Result<Vec<SocketAddr>> {
    resolve_with_timeout(&format!("{}:0", host), timeout)
}

/// The default deadline as a `Duration`.
pub fn default_timeout() -> Duration {
    Duration::from_secs(DEFAULT_NET_TIMEOUT_SECS)
}
