//! The owned socket — the one value above the seam that names a descriptor.
//!
//! # Pipeline role
//!
//! Everything above the seam speaks in [`Sock`]; every platform call a
//! `Sock` makes goes through the `#[cfg]`-dispatched `sys` seam, so no
//! operating-system type appears here either.
//!
//! The reactor registrations armed on a descriptor belong to the carriers
//! that armed them, and the runtime is the one place that knows which: this
//! module reaches it through two runtime entries ([`axle_common::abi::io_symbol`]),
//! and never through the reactor's own C surface.
//!
//! # Entry / exit invariants
//!
//! Entry: a [`Sock`] owns its handle for its whole life and is minted only
//! inside this seam — the constructors here and the accept loop beside them —
//! so no path holds a handle it did not open and none of them ever answers the
//! platform's invalid handle as a live socket.
//!
//! Exit: every operation answers a [`SysResult`] — no operation panics, and the
//! descriptor is released exactly once — by `Drop` when no worker holds a
//! lease on it, by the last lease's drop otherwise — and `Drop` releases the
//! reactor registration armed on the descriptor before the handle can close.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::time::Duration;
use std::sync::Arc;

use axle_runtime::coro::RawSocketHandle;

use super::sock_shared::SockShared;
use super::{
    accept_raw, millis_of, recv_raw, send_raw, sys, BlockingWait, Shutdown, SysError, SysResult,
};
use crate::native::net::addr::{IpAddr, SocketAddr};

// The runtime's IO entries, reached by C symbol, not by a Rust path. Their
// spellings are `axle_common::abi::io_symbol`'s; the test below holds them.
unsafe extern "C" {
    /// Drop this thread's registration on `socket` — every key armed on it —
    /// before the descriptor closes. Idempotent.
    fn axle_io_release_socket(socket: i64);
    /// Tell every carrier that `socket` was closed: each attempts again the IO
    /// futures it armed on it, which then find it closed and settle.
    fn axle_io_abandon_socket(socket: i64);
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
    /// Whether the descriptor is in non-blocking mode. Kept with the
    /// descriptor rather than with whoever holds it, because the mode is the
    /// descriptor's: a connection installed into a socket after an earlier one
    /// was switched starts blocking whatever its holder last saw.
    nonblocking: AtomicBool,
    /// The close marks and the right to close the descriptor, shared with every
    /// worker waiting on it: a worker holds a lease, not this value.
    shared: Arc<SockShared>,
    /// The bound [`Sock::set_timeouts`] put on one blocking read or write, in
    /// milliseconds, `0` for none — kept here because a worker's readiness
    /// wait does not honour the one the kernel holds.
    wait_limit_millis: AtomicU32,
}

impl Drop for Sock {
    /// Releases the descriptor **and the reactor registration armed on it**;
    /// the descriptor's close itself waits for any lease a worker still holds.
    ///
    /// The registration goes first: the handle is an integer, and a concurrent
    /// open can take that number the moment `close` releases it, so a release
    /// reached afterwards would drop whatever descriptor took it — on a
    /// Windows completion port, the operations another socket has in flight.
    ///
    /// The release is this thread's: a pending IO future holds its own share,
    /// so the last drop happens on the carrier whose queue held the key.
    fn drop(&mut self) {
        // A worker still waiting on the handle — its task torn down under it —
        // stops at its next slice; its lease keeps the number from being
        // reused until it has.
        self.shared.mark_read_closed();
        self.shared.mark_write_closed();
        // SAFETY: a scalar naming a handle this `Sock` still owns; the runtime
        // borrows it to look the registration up and dereferences nothing. A
        // thread that armed no handle has no registration to find and returns
        // without a syscall.
        unsafe { axle_io_release_socket(self.raw as i64) };
        self.shared.release_owner();
    }
}

impl Sock {
    /// Take ownership of `raw`, a handle the seam just opened or accepted.
    pub(super) fn owning(raw: RawSocketHandle) -> Sock {
        Sock {
            raw,
            nonblocking: AtomicBool::new(false),
            shared: SockShared::new(raw),
            wait_limit_millis: AtomicU32::new(0),
        }
    }

    /// Mark the socket closed in both directions by its owner. A blocking read
    /// waiting on it then ends as end of stream, and a blocking write as
    /// [`SysError::Closed`], within one readiness slice — whatever the platform
    /// does to a call already in the kernel.
    pub(crate) fn mark_closed(&self) {
        self.mark_read_closed();
        self.mark_write_closed();
    }

    /// Mark reads closed: a blocking read waiting on the socket ends as end of
    /// stream, and a write is left alone.
    pub(crate) fn mark_read_closed(&self) {
        self.shared.mark_read_closed();
    }

    /// Mark writes closed: a blocking write waiting on the socket ends as
    /// [`SysError::Closed`], and a read is left alone.
    pub(crate) fn mark_write_closed(&self) {
        self.shared.mark_write_closed();
    }

    /// Whether reads on the socket were closed by its owner.
    pub(crate) fn is_read_closed(&self) -> bool {
        self.shared.is_read_closed()
    }

    /// Whether writes on the socket were closed by its owner.
    pub(crate) fn is_write_closed(&self) -> bool {
        self.shared.is_write_closed()
    }

    /// What a worker needs to run a blocking read or write on this socket
    /// without owning it: a lease that keeps the descriptor open, the close
    /// marks it reads, and the current bound.
    pub(crate) fn blocking_wait(&self) -> BlockingWait {
        let millis = self.wait_limit_millis.load(Ordering::Acquire);
        BlockingWait::new(
            self.shared.lease(),
            (millis > 0).then(|| Duration::from_millis(u64::from(millis))),
        )
    }

    /// Whether the owner bounded how long one read or write may wait.
    pub(crate) fn has_wait_limit(&self) -> bool {
        self.wait_limit_millis.load(Ordering::Acquire) > 0
    }

    /// The handle, for the reactor to arm. Borrowed, never transferred: the
    /// `Sock` stays the owner and the registration never outlives it.
    pub(crate) fn raw(&self) -> RawSocketHandle {
        self.raw
    }

    /// Wake every IO future parked on this socket, wherever it was armed, so it
    /// settles instead of waiting for a readiness a closed socket may never
    /// report. Called by a `close()` that leaves the descriptor to the futures
    /// still holding it.
    pub(crate) fn abandon(&self) {
        // SAFETY: a scalar naming a handle this `Sock` still owns; the runtime
        // only posts it to the carriers' mailboxes.
        unsafe { axle_io_abandon_socket(self.raw as i64) };
    }

    /// Open a blocking TCP socket of the family `addr` belongs to.
    fn open_for(addr: &SocketAddr) -> SysResult<Sock> {
        sys::prime();
        let v6 = matches!(addr.ip, IpAddr::V6(_));
        sys::open(v6).map(Sock::owning).map_err(SysError::Os)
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
    /// in flight — the readiness-driven path of a launched `connect`, which watches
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
        accept_raw(self.raw)
    }

    /// The address this socket is bound to — the port an ephemeral bind was
    /// actually given.
    pub(crate) fn local_addr(&self) -> SysResult<SocketAddr> {
        sys::local_addr(self.raw).map_err(SysError::Os)
    }

    /// The address of the peer this socket is connected to, as the kernel
    /// holds it — the resolved address, whatever name the connect was given.
    pub(crate) fn peer_addr(&self) -> SysResult<SocketAddr> {
        sys::peer_addr(self.raw).map_err(SysError::Os)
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
        recv_raw(self.raw, buf)
    }

    /// Hand `data` to the kernel, answering how much it accepted. A short
    /// write is normal and is the caller's to resume.
    pub(crate) fn send(&self, data: &[u8]) -> SysResult<usize> {
        send_raw(self.raw, data)
    }

    /// Send every byte of `data`, blocking until the kernel has taken them
    /// all. A peer that stops accepting mid-write is reported rather than
    /// looped on forever: a zero-length send on a blocking socket means the
    /// connection is gone.
    #[cfg(test)]
    pub(crate) fn send_all(&self, data: &[u8]) -> SysResult<()> {
        self.blocking_wait().send_all(data)
    }

    /// Close one or both directions without releasing the handle.
    pub(crate) fn shutdown(&self, how: Shutdown) -> SysResult<()> {
        sys::shutdown(self.raw, how).map_err(SysError::Os)
    }

    /// Put the socket in non-blocking mode, or take it out of it.
    pub(crate) fn set_nonblocking(&self, on: bool) -> SysResult<()> {
        sys::set_nonblocking(self.raw, on).map_err(SysError::Os)?;
        self.nonblocking.store(on, Ordering::Release);
        Ok(())
    }

    /// Whether the descriptor is in non-blocking mode — the mode a launched
    /// function's waits switch it to, and the one in which a call can be tried in place.
    pub(crate) fn is_nonblocking(&self) -> bool {
        self.nonblocking.load(Ordering::Acquire)
    }

    /// Bound how long a blocking read or write may wait. `None` restores the
    /// platform default, which is to wait indefinitely.
    ///
    /// Both directions, because a peer that stops reading hangs a write
    /// exactly as a peer that stops writing hangs a read. The bound is set on
    /// the kernel, for a call made in place, and kept for [`BlockingWait`],
    /// whose readiness slices the kernel's does not reach.
    pub(crate) fn set_timeouts(&self, wait: Option<Duration>) -> SysResult<()> {
        let millis = wait.map(millis_of);
        sys::set_timeouts(self.raw, millis).map_err(SysError::Os)?;
        self.wait_limit_millis
            .store(millis.unwrap_or(0), Ordering::Release);
        Ok(())
    }

    /// Wait until the socket is writable or `timeout` elapses; `false` when
    /// the deadline came first.
    fn wait_writable(&self, timeout: Duration) -> SysResult<bool> {
        sys::wait_writable(self.raw, millis_of(timeout)).map_err(SysError::Os)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::io_symbol;

    /// The two entries this module declares are the ones the ABI table names:
    /// a rename on either side is a link failure, and this says which spelling
    /// moved.
    #[test]
    fn test_declared_runtime_entries_are_the_abi_table_spellings() {
        assert_eq!(
            stringify!(axle_io_release_socket),
            io_symbol::RELEASE_SOCKET
        );
        assert_eq!(
            stringify!(axle_io_abandon_socket),
            io_symbol::ABANDON_SOCKET
        );
    }
}
