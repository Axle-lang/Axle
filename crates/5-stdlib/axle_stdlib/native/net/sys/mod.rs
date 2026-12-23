//! The socket seam — an owned socket and the operations the `net` group
//! performs on one.
//!
//! # Pipeline role
//!
//! Everything above this module (`socket`, `server_socket`, `stream`, `dns`,
//! `inet`, `socket_wait`) speaks in [`Sock`] and [`super::addr::SocketAddr`] and
//! names no operating-system type at all. The owned socket itself is [`sock`];
//! **the platform lives in the two `sys_*` folders and nowhere else**, the
//! shape `axle_runtime::os_time` and `axle_runtime::sync` already follow, so
//! `check_platform_cross.sh` can hold the line: a unix-only call outside the
//! seam breaks Windows silently, and a Windows-only one breaks unix just as
//! silently.
//!
//! `std::net::{TcpStream, TcpListener}` answer the same questions. What
//! naming them costs is not the code they run but the **link edge**: the
//! object holding this crate's `extern "C"` entry points names every `std`
//! symbol it reaches, so the linker pulls `std`'s codegen unit — panic hook,
//! DWARF backtrace reader, symbol demangler — into every compiled Axle
//! program, whether or not a socket is ever opened.
//!
//! # Entry / exit invariants
//!
//! Entry: a [`Sock`] owns its handle for its whole life. It is created only
//! by the seam's constructors, so no path holds a handle it did not open, and
//! none of them ever answers the platform's invalid handle as a live socket.
//!
//! Exit: every operation answers a [`SysResult`] — no operation panics, and
//! the descriptor is released exactly once, by [`Sock`]'s `Drop`, which drops
//! the reactor registration armed on it before it closes the handle. A blocking
//! call interrupted by a signal is retried rather than surfaced, because
//! `EINTR` is not a failure of the operation the caller asked for.

use core::fmt;
use core::time::Duration;
use std::ffi::CString;

use axle_runtime::coro::RawSocketHandle;

use super::addr::SocketAddr;
use super::refusal::Refusal;

#[cfg(windows)]
#[path = "sys_windows/mod.rs"]
mod sys;

#[cfg(all(unix, not(windows)))]
#[path = "sys_unix/mod.rs"]
mod sys;

// A target with neither seam reaches this, and the message names the file to
// add rather than leaving a link-time mystery.
#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_stdlib: net has no socket primitives for this target — add a `sys_*.rs` seam beside the windows and unix ones"
);

mod blocking_wait;
mod sock;
mod sock_shared;

// The seam's owned socket is named `sys::Sock` above it: the modules that use
// it ask the seam for a socket, not for the file that defines one.
pub(crate) use blocking_wait::BlockingWait;
pub(crate) use sock::Sock;

/// How much of a connection a `shutdown` closes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shutdown {
    /// Stop receiving; the peer sees no change until it writes.
    Read,
    /// Send a FIN — the peer reads end-of-stream.
    Write,
    /// Both directions.
    Both,
}

/// Whether a lookup may consult the name service, or must read its input as a
/// numeric literal.
///
/// A named type rather than a `bool`, because the two readings differ by a
/// blocking network round trip and a call site must say which it meant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Lookup {
    /// Resolve the host through the platform resolver; may block.
    Resolver,
    /// Accept only a numeric address literal; never consults the network.
    NumericOnly,
}

/// What a socket operation reports when it does not succeed.
#[derive(Clone, Debug)]
pub(crate) enum SysError {
    /// The operating system's own code — `errno` on unix, a Winsock code on
    /// Windows.
    Os(i32),
    /// A name lookup failed, with the platform's wording for why.
    Lookup {
        /// The resolver's code, in the platform's own numbering.
        code: i32,
        /// What that code means.
        reason: &'static str,
    },
    /// The deadline the caller set elapsed before the operation finished.
    TimedOut,
    /// The lookup was never started: the platform refused the worker thread
    /// the deadline is enforced with.
    ///
    /// Its own variant rather than folded onto [`SysError::TimedOut`], which
    /// it superficially resembles: a timeout is worth retrying against a
    /// slow resolver, and this is a machine out of threads, where the same
    /// retry loop is what makes it worse.
    NoWorker,
    /// The socket was closed while the operation waited on it.
    Closed,
    /// The socket was already closed when the operation reached it.
    ///
    /// Its own variant rather than [`SysError::Closed`]: a call that never
    /// waited was made on a socket its program had already given up, which is
    /// a different mistake to look for than a close racing a wait.
    AlreadyClosed,
}

/// The result every operation in this module answers.
pub(crate) type SysResult<T> = Result<T, SysError>;

impl SysError {
    /// The error of a connection that stopped taking bytes: a send the kernel
    /// accepted nothing of.
    pub(crate) fn peer_gone() -> Self {
        SysError::Os(sys::CONNECTION_RESET)
    }

    /// Whether the operation would have blocked — the answer a non-blocking
    /// socket gives when it has nothing to do yet.
    ///
    /// The direction matters: this is the one failure a parked operation treats as
    /// "come back later" rather than as an error, so a code wrongly reported
    /// here parks a future that will never be retried, and one wrongly
    /// withheld raises on a socket that is merely idle.
    pub(crate) fn is_would_block(&self) -> bool {
        matches!(self, SysError::Os(code) if sys::is_would_block(*code))
    }
}

impl fmt::Display for SysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SysError::Os(code) => match sys::describe(*code) {
                Some(text) => write!(f, "{}", text),
                None => write!(f, "os error {}", code),
            },
            SysError::Lookup { code, reason } => write!(f, "{} (resolver code {})", reason, code),
            SysError::TimedOut => f.write_str("operation timed out"),
            SysError::NoWorker => {
                f.write_str("the platform refused a thread to bound the lookup with")
            }
            SysError::Closed => write!(f, "{}", Refusal::ClosedWhileWaiting),
            SysError::AlreadyClosed => write!(f, "{}", Refusal::AlreadyClosed),
        }
    }
}

/// Take the next pending connection on `raw`, with the peer's address.
///
/// Free on the handle rather than a method: a worker must not receive the
/// owning [`Sock`], whose `Drop` closes the descriptor and disarms the reactor.
/// Both accept paths reach this retry loop, so either absorbs a signal.
pub(crate) fn accept_raw(raw: RawSocketHandle) -> SysResult<(Sock, SocketAddr)> {
    loop {
        match sys::accept(raw) {
            Ok((peer, peer_addr)) => return Ok((Sock::owning(peer), peer_addr)),
            Err(code) if sys::is_interrupted(code) => continue,
            Err(code) => return Err(SysError::Os(code)),
        }
    }
}

/// How long a blocking call a worker runs waits for readiness before it looks
/// again at its owner's close mark — the listener's for an accept, the
/// socket's for a read or a write ([`BlockingWait`]).
///
/// A design bound on how long a `close()` takes to reach a call a worker is
/// parked in — and so on how long the port stays taken after it.
const POLL_SLICE_MILLIS: u32 = 50;

/// How many completed connections a listener asks the kernel to queue: the
/// platform's own ceiling.
///
/// Every platform reads a backlog above its ceiling as that ceiling — this is
/// Winsock's `SOMAXCONN` itself, and a unix kernel clamps it to its configured
/// maximum (`net.core.somaxconn`, `kern.ipc.somaxconn`) — so one value asks
/// each for the most it will give. A fixed small backlog refuses a burst of
/// clients the machine was configured to absorb.
pub(crate) const LISTEN_BACKLOG_MAX: i32 = i32::MAX;

/// Accept the next connection on `raw`, waiting for one until `closed` is set.
///
/// `raw` must be a **non-blocking** listener. Readiness wakes every acceptor
/// waiting on it and only one takes the connection: on a blocking listener the
/// others would enter `accept(2)` and sleep in the kernel, where neither a
/// `close()` nor the closed mark reaches them, holding the port and accepting
/// the next client after the close. Non-blocking, a lost race answers "would
/// block" and goes back to the sliced readiness wait, which reads the mark.
pub(crate) fn accept_until_closed(
    raw: RawSocketHandle,
    closed: &core::sync::atomic::AtomicBool,
) -> SysResult<(Sock, SocketAddr)> {
    if closed.load(core::sync::atomic::Ordering::Acquire) {
        return Err(SysError::AlreadyClosed);
    }
    loop {
        if closed.load(core::sync::atomic::Ordering::Acquire) {
            return Err(SysError::Closed);
        }
        if !sys::wait_readable(raw, POLL_SLICE_MILLIS).map_err(SysError::Os)? {
            continue;
        }
        match accept_raw(raw) {
            Err(e) if e.is_would_block() => continue,
            accepted => return accepted,
        }
    }
}

/// Read into `buf` on `raw`, retrying a call a signal interrupted.
///
/// Free on the handle for the same reason as [`accept_raw`], and the contract
/// is [`Sock::recv`]'s — a short read is what arrived, `0` is the peer's own
/// end of stream.
pub(crate) fn recv_raw(raw: RawSocketHandle, buf: &mut [u8]) -> SysResult<usize> {
    loop {
        match sys::recv(raw, buf) {
            Ok(read) => return Ok(read),
            Err(code) if sys::is_interrupted(code) => continue,
            Err(code) => return Err(SysError::Os(code)),
        }
    }
}

/// Hand `data` to the kernel on `raw`, retrying a call a signal interrupted.
///
/// Free on the handle for the same reason as [`accept_raw`]; [`Sock::send`] is
/// the contract.
pub(crate) fn send_raw(raw: RawSocketHandle, data: &[u8]) -> SysResult<usize> {
    loop {
        match sys::send(raw, data) {
            Ok(sent) => return Ok(sent),
            Err(code) if sys::is_interrupted(code) => continue,
            Err(code) => return Err(SysError::Os(code)),
        }
    }
}

/// A duration as whole milliseconds, clamped rather than wrapped — a wrap
/// would turn a long deadline into an immediate one, which is the failure a
/// caller would least expect from asking to wait *longer*. A sub-millisecond
/// wait rounds up to one: truncating it to zero would read as "no limit" to
/// the OS timeout options and to the blocking wait alike.
fn millis_of(wait: Duration) -> u32 {
    let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    match wait.is_zero() {
        true => millis,
        false => millis.max(1),
    }
}

/// Resolve `host` and `port` into the addresses to try, in the order the
/// platform ranks them.
///
/// `Lookup::NumericOnly` is what distinguishes an address literal from a name
/// without touching the network — the question a launched `connect` asks before
/// deciding whether it may run on the event-loop thread at all.
pub(crate) fn resolve(host: &str, port: u16, mode: Lookup) -> SysResult<Vec<SocketAddr>> {
    // A NUL inside the text would truncate the name the resolver is asked
    // for, so the shorter name is refused rather than looked up.
    let name = CString::new(host).map_err(|_| SysError::Lookup {
        code: 0,
        reason: "the host name carries a NUL byte",
    })?;
    sys::prime();
    sys::resolve(&name, port, mode == Lookup::NumericOnly)
}

/// Room for the longest host name either platform reports, plus its
/// terminator. A name longer than this is truncated by the system call
/// rather than by us.
pub(super) const HOSTNAME_BYTES: usize = 256;

/// The text a `gethostname` buffer holds: bytes up to the first NUL.
///
/// `None` for an empty answer or one that is not UTF-8. Truncating at the
/// NUL is not optional — the system leaves the rest of the buffer as it
/// found it, and reading the whole of it would append that.
pub(super) fn name_of(buf: &[u8]) -> Option<String> {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let text = String::from_utf8(buf.get(..end)?.to_vec()).ok()?;
    (!text.is_empty()).then_some(text)
}

/// The name this machine publishes for itself, or `None` when the system
/// will not answer.
///
/// The question belongs to the socket seam rather than to the environment:
/// a variable naming the host is set by whoever launched the process and
/// says what they wrote, while this is what the machine answers a resolver.
pub(crate) fn hostname() -> Option<String> {
    sys::prime();
    sys::hostname()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::net::addr::IpAddr;

    /// A loopback listener reports the ephemeral port it was actually given,
    /// and a client connects to it — the round trip every socket verb above
    /// this module is built on.
    #[test]
    fn test_bind_listen_then_connect_carries_bytes_both_ways() {
        let any = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0);
        let listener = Sock::bind_listen(&any, 16).expect("bind a loopback listener");
        let bound = listener.local_addr().expect("the bound address");
        assert_ne!(bound.port, 0, "an ephemeral bind must report a real port");

        let client = Sock::connect_timeout(&bound, Duration::from_secs(5)).expect("connect");
        let (peer, _addr) = listener.accept().expect("accept");

        client.send_all(b"ping").expect("send");
        let mut buf = [0u8; 8];
        let read = peer.recv(&mut buf).expect("recv");
        assert_eq!(&buf[..read], b"ping");
    }

    /// A connect to a port nothing listens on fails rather than hanging, and
    /// the failure carries a readable reason.
    #[test]
    fn test_connect_to_a_closed_port_is_an_error() {
        // Bound then dropped: the port is known to be free.
        let any = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0);
        let probe = Sock::bind_listen(&any, 1).expect("bind a probe listener");
        let closed = probe.local_addr().expect("the bound address");
        drop(probe);

        let err = Sock::connect_timeout(&closed, Duration::from_secs(2))
            .expect_err("a closed port must refuse the connection");
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn test_resolve_numeric_only_accepts_a_literal_and_refuses_a_name() {
        let literal = resolve("127.0.0.1", 80, Lookup::NumericOnly).expect("a literal resolves");
        assert_eq!(
            literal.first().map(|a| a.ip),
            Some(IpAddr::V4([127, 0, 0, 1]))
        );
        assert!(resolve("localhost", 80, Lookup::NumericOnly).is_err());
    }

    #[test]
    fn test_resolve_localhost_yields_a_loopback_address() {
        let addrs = resolve("localhost", 0, Lookup::Resolver).expect("localhost resolves");
        assert!(
            addrs
                .iter()
                .all(|a| a.ip.to_string() == "127.0.0.1" || a.ip.to_string() == "::1"),
            "localhost must resolve to loopback only: {addrs:?}"
        );
    }

    #[test]
    fn test_millis_of_rounds_a_sub_millisecond_wait_up_to_one() {
        assert_eq!(millis_of(Duration::from_micros(500)), 1);
        assert_eq!(millis_of(Duration::from_millis(7)), 7);
        assert_eq!(millis_of(Duration::ZERO), 0);
        assert_eq!(millis_of(Duration::from_secs(u64::MAX / 2)), u32::MAX);
    }

    #[test]
    fn test_resolve_refuses_a_host_carrying_a_nul() {
        assert!(resolve("bad\0host", 80, Lookup::Resolver).is_err());
    }
}
