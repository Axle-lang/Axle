//! Shared deadline helpers for the net group.
//!
//! # Pipeline role
//!
//! The platform resolver ([`super::sys::resolve`]) has no time bound of its
//! own — a mis-configured or hostile name server can hold the calling thread
//! for as long as it likes. Every net entry point that resolves a name goes
//! through here instead, so it either answers within the deadline or reports
//! a clean timeout.
//!
//! It bounds every lookup, on a stack or in a task. What waits for the answer is
//! never a carrier: a worker ([`super::blocking`]) or an offload job. The
//! deadline is enforced against the resolver thread, which the waiter can stop
//! waiting for but nothing can stop.
//!
//! # Why the thread and the channel are the runtime's
//!
//! `std::thread::spawn` and `std::sync::mpsc` would do the same job in fewer
//! lines and would put `std` in the object every compiled program links: an
//! archive fuses its codegen units, so one undefined `std` symbol here drags
//! `std`'s own unit — the panic hook, the DWARF backtrace reader, the symbol
//! demangler — into a binary that never calls any of it.
//! [`axle_runtime::os_thread`] and [`axle_runtime::sync`] are the seams that
//! answer the same two questions with no such edge.
//!
//! # Entry / exit invariants
//!
//! Entry: `host` is a name or a numeric literal; `port` is the port to attach
//! to every address the lookup yields.
//!
//! Exit: the call returns within `timeout`, or answers
//! [`SysError::TimedOut`](super::sys::SysError::TimedOut). The worker is
//! detached and is *not* cancelled on a timeout: the platform resolver holds
//! a blocking syscall that nothing short of an OS-specific kill can
//! interrupt, so the worker runs to its own conclusion and its answer is
//! dropped. That is the cost of the bound, and it is paid once per timed-out
//! lookup rather than per call.

use core::time::Duration;

use axle_runtime::os_thread;
use axle_runtime::sync::oneshot;

use super::addr::SocketAddr;
use super::sys::{self, Lookup, SysError, SysResult};

/// Default deadline for any net-stdlib resolver or connect.
pub(crate) const DEFAULT_NET_TIMEOUT_SECS: u64 = 30;

/// What a debugger and a profiler show for the detached resolver worker.
const RESOLVER_THREAD_NAME: &str = "axle-net-resolve";

/// Resolve `host` and `port` under a hard deadline.
pub(crate) fn resolve_with_timeout(
    host: &str,
    port: u16,
    timeout: Duration,
) -> SysResult<Vec<SocketAddr>> {
    let owned = host.to_string();
    let (tx, rx) = oneshot();
    // Detached — see the module header for why it cannot be cancelled. The
    // handle is dropped straight away and its `Drop` hands the thread to the
    // platform to reclaim, which is what detaching means here.
    let started = os_thread::spawn(RESOLVER_THREAD_NAME, move || {
        tx.send(sys::resolve(&owned, port, Lookup::Resolver));
    });
    if started.is_none() {
        // The worker never ran, so no answer is coming. Reported as itself:
        // waiting out the deadline first would spend it proving something
        // already known.
        return Err(SysError::NoWorker);
    }
    // `None` is the deadline reached with nothing to show for it: the sender
    // lives in the worker, and the worker sends before it ends.
    rx.recv_timeout(timeout).unwrap_or(Err(SysError::TimedOut))
}

/// Resolve `host` alone, with no port attached — the shape the `InetAddress`
/// and DNS surfaces ask for, where only the address is read back.
pub(crate) fn resolve_host_with_timeout(
    host: &str,
    timeout: Duration,
) -> SysResult<Vec<SocketAddr>> {
    resolve_with_timeout(host, 0, timeout)
}

/// The default deadline as a `Duration`.
pub(crate) fn default_timeout() -> Duration {
    Duration::from_secs(DEFAULT_NET_TIMEOUT_SECS)
}
