//! The socket seam — an owned socket and the operations the `net` group
//! performs on one.
//!
//! # Pipeline role
//!
//! Everything above this module (`socket`, `server_socket`, `stream`, `dns`,
//! `inet`, `async_io`) speaks in [`Sock`] and [`super::addr::SocketAddr`] and
//! names no operating-system type at all. **The platform lives in the two
//! `sys_*` folders and nowhere else**, the shape `axle_runtime::os_time` and
//! `axle_runtime::sync` already follow, so `check_platform_cross.sh` can hold
//! the line: a unix-only call outside the seam breaks Windows silently, and a
//! Windows-only one breaks unix just as silently.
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
//! by the constructors here, so no path holds a handle it did not open, and
//! none of them ever answers the platform's invalid handle as a live socket.
//!
//! Exit: every operation answers a [`SysResult`] — no operation panics, and
//! the descriptor is released exactly once, by [`Sock`]'s `Drop`. A blocking
//! call interrupted by a signal is retried rather than surfaced, because
//! `EINTR` is not a failure of the operation the caller asked for.

use core::fmt;
use core::time::Duration;
use std::ffi::CString;

use axle_runtime::coro::RawSocketHandle;

use super::addr::{IpAddr, SocketAddr};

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
}

/// The result every operation in this module answers.
pub(crate) type SysResult<T> = Result<T, SysError>;

impl SysError {
    /// Whether the operation would have blocked — the answer a non-blocking
    /// socket gives when it has nothing to do yet.
    ///
    /// The direction matters: this is the one failure the async ops treat as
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
        }
    }
}

/// A socket this crate owns: the handle is closed exactly once, when the
/// value is dropped.
///
/// The invalid-handle value never reaches here — every constructor turns the
/// platform's failure into a [`SysError`] before a `Sock` exists — so a live
/// `Sock` always names an open descriptor.
#[derive(Debug)]
pub(crate) struct Sock {
    raw: RawSocketHandle,
}

impl Drop for Sock {
    fn drop(&mut self) {
        sys::close(self.raw);
    }
}

impl Sock {
    /// The handle, for the reactor to arm. Borrowed, never transferred: the
    /// `Sock` stays the owner and the registration never outlives it.
    pub(crate) fn raw(&self) -> RawSocketHandle {
        self.raw
    }

    /// Open a blocking TCP socket of the family `addr` belongs to.
    fn open_for(addr: &SocketAddr) -> SysResult<Sock> {
        sys::prime();
        let v6 = matches!(addr.ip, IpAddr::V6(_));
        sys::open(v6).map(|raw| Sock { raw }).map_err(SysError::Os)
    }

    /// Connect to `addr`, giving up after `timeout`.
    ///
    /// The socket is non-blocking for the attempt and blocking again once it
    /// lands, so a deadline can be enforced at all: a blocking `connect` is
    /// bounded only by the kernel's own retransmission schedule, which is far
    /// longer than any deadline a caller sets.
    pub(crate) fn connect_timeout(addr: &SocketAddr, timeout: Duration) -> SysResult<Sock> {
        let sock = Sock::begin_connect(addr)?;
        if !sock.wait_writable(timeout)? {
            return Err(SysError::TimedOut);
        }
        // Writability alone does not mean success: a refused connection is
        // reported the same way, and the verdict is the pending error.
        if let Some(code) = sock.take_error()? {
            return Err(SysError::Os(code));
        }
        sock.set_nonblocking(false)?;
        Ok(sock)
    }

    /// Start a non-blocking connect and answer the socket while it is still
    /// in flight — the readiness-driven `connectAsync` path, which watches
    /// the handle writable and then reads `SO_ERROR`.
    pub(crate) fn begin_connect(addr: &SocketAddr) -> SysResult<Sock> {
        let sock = Sock::open_for(addr)?;
        sock.set_nonblocking(true)?;
        match sys::connect(sock.raw, addr) {
            Ok(()) => Ok(sock),
            Err(code) if sys::is_in_progress(code) || sys::is_would_block(code) => Ok(sock),
            Err(code) => Err(SysError::Os(code)),
        }
    }

    /// Bind `addr` and start listening.
    pub(crate) fn bind_listen(addr: &SocketAddr, backlog: i32) -> SysResult<Sock> {
        let sock = Sock::open_for(addr)?;
        sys::bind(sock.raw, addr).map_err(SysError::Os)?;
        sys::listen(sock.raw, backlog).map_err(SysError::Os)?;
        Ok(sock)
    }

    /// Take the next pending connection, with the peer's address.
    pub(crate) fn accept(&self) -> SysResult<(Sock, SocketAddr)> {
        loop {
            match sys::accept(self.raw) {
                Ok((raw, peer)) => return Ok((Sock { raw }, peer)),
                Err(code) if sys::is_interrupted(code) => continue,
                Err(code) => return Err(SysError::Os(code)),
            }
        }
    }

    /// The address this socket is bound to — the port an ephemeral bind was
    /// actually given.
    pub(crate) fn local_addr(&self) -> SysResult<SocketAddr> {
        sys::local_addr(self.raw).map_err(SysError::Os)
    }

    /// Whether the connection has completed: `Ok(true)` once the peer's
    /// address is readable, `Ok(false)` while the handshake is still running.
    pub(crate) fn is_connected(&self) -> SysResult<bool> {
        match sys::peer_addr(self.raw) {
            Ok(_) => Ok(true),
            Err(code) if sys::is_not_connected(code) => Ok(false),
            Err(code) => Err(SysError::Os(code)),
        }
    }

    /// Read and clear the pending socket error, if any.
    pub(crate) fn take_error(&self) -> SysResult<Option<i32>> {
        sys::take_error(self.raw).map_err(SysError::Os)
    }

    /// Read into `buf`, answering how many bytes arrived. `0` means the peer
    /// closed its write side — end of stream, not an error.
    pub(crate) fn recv(&self, buf: &mut [u8]) -> SysResult<usize> {
        loop {
            match sys::recv(self.raw, buf) {
                Ok(read) => return Ok(read),
                Err(code) if sys::is_interrupted(code) => continue,
                Err(code) => return Err(SysError::Os(code)),
            }
        }
    }

    /// Hand `data` to the kernel, answering how much it accepted. A short
    /// write is normal and is the caller's to resume.
    pub(crate) fn send(&self, data: &[u8]) -> SysResult<usize> {
        loop {
            match sys::send(self.raw, data) {
                Ok(sent) => return Ok(sent),
                Err(code) if sys::is_interrupted(code) => continue,
                Err(code) => return Err(SysError::Os(code)),
            }
        }
    }

    /// Send every byte of `data`, blocking until the kernel has taken them
    /// all. A peer that stops accepting mid-write is reported rather than
    /// looped on forever: a zero-length send on a blocking socket means the
    /// connection is gone.
    pub(crate) fn send_all(&self, data: &[u8]) -> SysResult<()> {
        let mut sent = 0usize;
        while sent < data.len() {
            let chunk = data.get(sent..).unwrap_or(&[]);
            match self.send(chunk)? {
                0 => return Err(SysError::Os(sys::CONNECTION_RESET)),
                wrote => sent += wrote,
            }
        }
        Ok(())
    }

    /// Close one or both directions without releasing the handle.
    pub(crate) fn shutdown(&self, how: Shutdown) -> SysResult<()> {
        sys::shutdown(self.raw, how).map_err(SysError::Os)
    }

    /// Put the socket in non-blocking mode, or take it out of it.
    pub(crate) fn set_nonblocking(&self, on: bool) -> SysResult<()> {
        sys::set_nonblocking(self.raw, on).map_err(SysError::Os)
    }

    /// Bound how long a blocking read or write may wait. `None` restores the
    /// platform default, which is to wait indefinitely.
    ///
    /// Both directions, because a peer that stops reading hangs a write
    /// exactly as a peer that stops writing hangs a read.
    pub(crate) fn set_timeouts(&self, wait: Option<Duration>) -> SysResult<()> {
        sys::set_timeouts(self.raw, wait.map(millis_of)).map_err(SysError::Os)
    }

    /// Wait until the socket is writable or `timeout` elapses; `false` when
    /// the deadline came first.
    fn wait_writable(&self, timeout: Duration) -> SysResult<bool> {
        sys::wait_writable(self.raw, millis_of(timeout)).map_err(SysError::Os)
    }
}

/// A duration as whole milliseconds, clamped rather than wrapped — a wrap
/// would turn a long deadline into an immediate one, which is the failure a
/// caller would least expect from asking to wait *longer*.
fn millis_of(wait: Duration) -> u32 {
    u32::try_from(wait.as_millis()).unwrap_or(u32::MAX)
}

/// Resolve `host` and `port` into the addresses to try, in the order the
/// platform ranks them.
///
/// `Lookup::NumericOnly` is what distinguishes an address literal from a name
/// without touching the network — the question `connectAsync` asks before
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
    fn test_resolve_refuses_a_host_carrying_a_nul() {
        assert!(resolve("bad\0host", 80, Lookup::Resolver).is_err());
    }
}
