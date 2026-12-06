//! The Windows half of the socket seam — Winsock 2.
//!
//! # Pipeline role
//!
//! One of the two implementations [`super`] selects between; the surface is
//! identical to the unix one's and nothing above the seam knows which it got.
//! This file holds the socket operations; the declarations, the `sockaddr`
//! encoding, the name lookup and the error wording are the four submodules
//! beside it.
//!
//! # Entry / exit invariants
//!
//! Entry: [`prime`] has run before any other call here. Every entry point
//! that creates a socket or resolves a name calls it, because Winsock answers
//! `WSANOTINITIALISED` to a process that has not started it — a failure that
//! reads as a network fault rather than as a missing call.
//!
//! Exit: a failing call answers the Winsock code it left, and a socket is
//! closed exactly once — an error path that has not yet handed ownership on
//! closes what it opened. Two properties are stated at creation rather than
//! assumed: the socket is overlapped, which is what the event queue needs to
//! watch it, and it is not inheritable, so a spawned child does not keep a
//! connection alive after the program that opened it is gone.

use core::ffi::{c_int, c_long, c_void};
use core::sync::atomic::{AtomicBool, Ordering};
use core::{mem, ptr};

use axle_runtime::coro::RawSocketHandle;

use super::Shutdown;
use crate::native::net::addr::SocketAddr;

mod error;
mod ffi;
mod resolve;
mod sockaddr;

pub(in crate::native::net::sys) use error::{
    describe, is_in_progress, is_interrupted, is_not_connected, is_would_block, CONNECTION_RESET,
};
pub(in crate::native::net::sys) use resolve::resolve;

/// Whether `WSAStartup` has already run in this process.
///
/// No lock: `WSAStartup` is reference-counted and idempotent, so two threads
/// racing here start Winsock twice and nothing is lost — the flag saves the
/// repeat rather than guarding a one-shot. The release/acquire pair is what
/// makes a `true` mean "startup has *returned*" and not merely "has begun".
static WINSOCK_READY: AtomicBool = AtomicBool::new(false);

/// Start Winsock if it is not already running.
///
/// No matching `WSACleanup`: the reference it takes is meant to last as long
/// as the process, and the system releases it at exit.
pub(super) fn prime() {
    if WINSOCK_READY.load(Ordering::Acquire) {
        return;
    }
    let mut data = [0u8; ffi::WSADATA_BYTES];
    // SAFETY: `data` is larger than any `WSADATA` and outlives the call.
    let started = unsafe { ffi::WSAStartup(ffi::WINSOCK_VERSION, data.as_mut_ptr()) };
    // A refused startup leaves the flag down, so the next call tries again and
    // the failure surfaces as the socket call's own error, not as a flag that
    // claims Winsock is up.
    if started == 0 {
        WINSOCK_READY.store(true, Ordering::Release);
    }
}

/// The last Winsock error on this thread.
pub(super) fn last_error() -> i32 {
    // SAFETY: a plain scalar read of this thread's Winsock error slot.
    unsafe { ffi::WSAGetLastError() }
}

/// The seam's handle width, as the runtime's reactor takes it. A
/// reinterpretation and not a value conversion: nothing on either side reads
/// the handle as a number, and the pair round-trips exactly.
fn as_handle(socket: ffi::Socket) -> RawSocketHandle {
    socket as RawSocketHandle
}

/// And back.
fn as_socket(handle: RawSocketHandle) -> ffi::Socket {
    handle as ffi::Socket
}

/// Open a blocking TCP socket, overlapped and not inheritable.
pub(super) fn open(v6: bool) -> Result<RawSocketHandle, i32> {
    prime();
    let family = if v6 { ffi::AF_INET6 } else { ffi::AF_INET };
    // SAFETY: a plain socket creation; the handle's ownership passes to the
    // caller, which wraps it in a `Sock` before anything can fail.
    let socket = unsafe {
        ffi::WSASocketW(
            family,
            ffi::SOCK_STREAM,
            0,
            ptr::null_mut(),
            0,
            ffi::WSA_FLAG_OVERLAPPED | ffi::WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if socket == ffi::INVALID_SOCKET {
        return Err(last_error());
    }
    Ok(as_handle(socket))
}

/// Release the socket.
pub(super) fn close(handle: RawSocketHandle) {
    // SAFETY: the caller is `Sock::drop`, which owns the handle and runs once.
    unsafe { ffi::closesocket(as_socket(handle)) };
}

/// Start a connection to `addr`.
pub(super) fn connect(handle: RawSocketHandle, addr: &SocketAddr) -> Result<(), i32> {
    let (storage, len) = sockaddr::storage_of(addr);
    // SAFETY: `storage` holds `len` initialised bytes of the family named in
    // its first field, and outlives the call.
    let rc = unsafe { ffi::connect(as_socket(handle), ptr::addr_of!(storage).cast(), len) };
    checked(rc)
}

/// Take `addr` as this socket's local address.
pub(super) fn bind(handle: RawSocketHandle, addr: &SocketAddr) -> Result<(), i32> {
    // No `SO_REUSEADDR`: on Windows it lets a second program bind a port
    // another already holds, which is a hijack rather than the quick rebind
    // the unix option grants.
    let (storage, len) = sockaddr::storage_of(addr);
    // SAFETY: as `connect`.
    let rc = unsafe { ffi::bind(as_socket(handle), ptr::addr_of!(storage).cast(), len) };
    checked(rc)
}

/// Start queueing incoming connections.
pub(super) fn listen(handle: RawSocketHandle, backlog: i32) -> Result<(), i32> {
    // SAFETY: the handle is a bound socket this module owns.
    let rc = unsafe { ffi::listen(as_socket(handle), backlog) };
    checked(rc)
}

/// Take the next queued connection, with the peer's address.
pub(super) fn accept(handle: RawSocketHandle) -> Result<(RawSocketHandle, SocketAddr), i32> {
    let mut storage = sockaddr::empty_storage();
    let mut len = mem::size_of::<ffi::SockAddrStorage>() as c_int;
    // SAFETY: the kernel writes at most `len` bytes into `storage` and
    // updates `len` to what it wrote.
    let peer = unsafe {
        ffi::accept(
            as_socket(handle),
            ptr::addr_of_mut!(storage).cast(),
            &mut len,
        )
    };
    if peer == ffi::INVALID_SOCKET {
        return Err(last_error());
    }
    // `accept` copies the listener's properties — inheritance, and the
    // non-blocking mode a listener is kept in — and both are ones this seam
    // states rather than inherits: the socket handed up starts blocking, as
    // the unix seam's does and as the `Sock` wrapping it records.
    // SAFETY: a socket is a kernel handle; clearing the inherit bit reads and
    // writes nothing else.
    unsafe { ffi::SetHandleInformation(peer as *mut c_void, ffi::HANDLE_FLAG_INHERIT, 0) };
    if let Err(code) = set_nonblocking(as_handle(peer), false) {
        // SAFETY: `peer` was opened above and has not been handed on.
        unsafe { ffi::closesocket(peer) };
        return Err(code);
    }
    match sockaddr::addr_of_storage(&storage) {
        Some(addr) => Ok((as_handle(peer), addr)),
        None => {
            // SAFETY: `peer` was opened above and has not been handed on.
            unsafe { ffi::closesocket(peer) };
            Err(ffi::WSAEAFNOSUPPORT)
        }
    }
}

/// The address this socket is bound to.
pub(super) fn local_addr(handle: RawSocketHandle) -> Result<SocketAddr, i32> {
    named_addr(handle, ffi::getsockname)
}

/// The address of the peer this socket is connected to.
pub(super) fn peer_addr(handle: RawSocketHandle) -> Result<SocketAddr, i32> {
    named_addr(handle, ffi::getpeername)
}

/// The shared body of `getsockname` and `getpeername` — the two differ only
/// in which end of the connection they name.
fn named_addr(
    handle: RawSocketHandle,
    query: unsafe extern "system" fn(ffi::Socket, *mut c_void, *mut c_int) -> c_int,
) -> Result<SocketAddr, i32> {
    let mut storage = sockaddr::empty_storage();
    let mut len = mem::size_of::<ffi::SockAddrStorage>() as c_int;
    // SAFETY: the kernel writes at most `len` bytes into `storage`.
    let rc = unsafe {
        query(
            as_socket(handle),
            ptr::addr_of_mut!(storage).cast(),
            &mut len,
        )
    };
    if rc == ffi::SOCKET_ERROR {
        return Err(last_error());
    }
    sockaddr::addr_of_storage(&storage).ok_or(ffi::WSAEAFNOSUPPORT)
}

/// Read and clear the socket's pending error.
pub(super) fn take_error(handle: RawSocketHandle) -> Result<Option<i32>, i32> {
    let mut code: c_int = 0;
    let mut len = mem::size_of::<c_int>() as c_int;
    // SAFETY: `code` is one int and `len` says so; `SO_ERROR` writes exactly
    // that and clears the socket's pending error.
    let rc = unsafe {
        ffi::getsockopt(
            as_socket(handle),
            ffi::SOL_SOCKET,
            ffi::SO_ERROR,
            ptr::addr_of_mut!(code).cast(),
            &mut len,
        )
    };
    if rc == ffi::SOCKET_ERROR {
        return Err(last_error());
    }
    Ok((code != 0).then_some(code))
}

/// Read what has arrived, up to the length of `buf`.
pub(super) fn recv(handle: RawSocketHandle, buf: &mut [u8]) -> Result<usize, i32> {
    let cap = clamp_len(buf.len());
    // SAFETY: the kernel writes at most `cap` bytes into `buf`, and `cap` is
    // no larger than the slice the caller holds for the call's duration.
    let read = unsafe { ffi::recv(as_socket(handle), buf.as_mut_ptr().cast(), cap, 0) };
    if read == ffi::SOCKET_ERROR {
        Err(last_error())
    } else {
        Ok(read.max(0) as usize)
    }
}

/// Hand `data` to the kernel, answering how much it took.
pub(super) fn send(handle: RawSocketHandle, data: &[u8]) -> Result<usize, i32> {
    let len = clamp_len(data.len());
    // SAFETY: the kernel reads at most `len` bytes from `data`, and `len` is
    // no larger than the slice the caller holds for the call's duration.
    let sent = unsafe { ffi::send(as_socket(handle), data.as_ptr().cast(), len, 0) };
    if sent == ffi::SOCKET_ERROR {
        Err(last_error())
    } else {
        Ok(sent.max(0) as usize)
    }
}

/// A buffer length as the `c_int` Winsock takes, clamped rather than wrapped:
/// a wrap would make a long buffer a negative length, which the API reads as
/// an error and the caller would read as a short transfer.
fn clamp_len(len: usize) -> c_int {
    c_int::try_from(len).unwrap_or(c_int::MAX)
}

/// Close one or both directions without releasing the socket.
pub(super) fn shutdown(handle: RawSocketHandle, how: Shutdown) -> Result<(), i32> {
    let how = match how {
        Shutdown::Read => ffi::SD_RECEIVE,
        Shutdown::Write => ffi::SD_SEND,
        Shutdown::Both => ffi::SD_BOTH,
    };
    // SAFETY: the handle is a socket this module owns.
    let rc = unsafe { ffi::shutdown(as_socket(handle), how) };
    checked(rc)
}

/// Put the socket in non-blocking mode, or take it out of it.
pub(super) fn set_nonblocking(handle: RawSocketHandle, on: bool) -> Result<(), i32> {
    let mut mode: u32 = u32::from(on);
    // SAFETY: `FIONBIO` reads one `u32` through `mode`, which outlives the
    // call.
    let rc = unsafe { ffi::ioctlsocket(as_socket(handle), ffi::FIONBIO, &mut mode) };
    checked(rc)
}

/// Bound how long a blocking read or write may wait.
pub(super) fn set_timeouts(handle: RawSocketHandle, millis: Option<u32>) -> Result<(), i32> {
    // Winsock takes the deadline as milliseconds, and `0` is how it spells
    // "wait indefinitely" — the platform default this restores.
    let wait: u32 = millis.unwrap_or(0);
    for name in [ffi::SO_RCVTIMEO, ffi::SO_SNDTIMEO] {
        // SAFETY: `wait` is one `u32` and the length says so.
        let rc = unsafe {
            ffi::setsockopt(
                as_socket(handle),
                ffi::SOL_SOCKET,
                name,
                ptr::addr_of!(wait).cast(),
                mem::size_of::<u32>() as c_int,
            )
        };
        if rc == ffi::SOCKET_ERROR {
            return Err(last_error());
        }
    }
    Ok(())
}

/// Wait until the socket is writable or `millis` elapses.
pub(super) fn wait_writable(handle: RawSocketHandle, millis: u32) -> Result<bool, i32> {
    let socket = as_socket(handle);
    let mut writable = ffi::FdSet {
        count: 1,
        sockets: [socket],
    };
    // A connect Windows refuses reports through the exception set and not the
    // write set, so watching only the latter would wait out the whole
    // deadline on a connection that was already declined.
    let mut failed = ffi::FdSet {
        count: 1,
        sockets: [socket],
    };
    let deadline = ffi::TimeVal {
        seconds: c_long::try_from(millis / 1000).unwrap_or(c_long::MAX),
        microseconds: c_long::try_from((millis % 1000) * 1000).unwrap_or(0),
    };
    // SAFETY: both sets name one live socket and the count says so; the
    // deadline outlives the call.
    let ready = unsafe {
        ffi::select(
            0,
            ptr::null_mut(),
            &mut writable,
            &mut failed,
            ptr::addr_of!(deadline),
        )
    };
    if ready == ffi::SOCKET_ERROR {
        return Err(last_error());
    }
    Ok(ready > 0)
}

/// Wait until the socket is readable — for a listener, until a connection is
/// queued — or `millis` elapses.
pub(super) fn wait_readable(handle: RawSocketHandle, millis: u32) -> Result<bool, i32> {
    let socket = as_socket(handle);
    let mut readable = ffi::FdSet {
        count: 1,
        sockets: [socket],
    };
    let deadline = ffi::TimeVal {
        seconds: c_long::try_from(millis / 1000).unwrap_or(c_long::MAX),
        microseconds: c_long::try_from((millis % 1000) * 1000).unwrap_or(0),
    };
    // SAFETY: the set names one live socket and the count says so; the
    // deadline outlives the call.
    let ready = unsafe {
        ffi::select(
            0,
            &mut readable,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::addr_of!(deadline),
        )
    };
    if ready == ffi::SOCKET_ERROR {
        return Err(last_error());
    }
    Ok(ready > 0)
}

/// The name this machine publishes for itself.
pub(super) fn hostname() -> Option<String> {
    prime();
    let mut buf = [0u8; super::HOSTNAME_BYTES];
    let cap = c_int::try_from(buf.len()).unwrap_or(c_int::MAX);
    // SAFETY: Winsock writes at most `cap` bytes into `buf`.
    let rc = unsafe { ffi::gethostname(buf.as_mut_ptr().cast(), cap) };
    if rc == ffi::SOCKET_ERROR {
        return None;
    }
    super::name_of(&buf)
}

/// A `c_int`-returning Winsock call, read as success or the error it left.
fn checked(rc: c_int) -> Result<(), i32> {
    if rc == ffi::SOCKET_ERROR {
        Err(last_error())
    } else {
        Ok(())
    }
}
