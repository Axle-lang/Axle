//! The unix half of the socket seam — BSD sockets on `libc`.
//!
//! # Pipeline role
//!
//! One of the two implementations [`super`] selects between; the surface is
//! identical to the Windows one's and nothing above the seam knows which it
//! got. This file holds the socket operations; the `sockaddr` encoding, the
//! name lookup and the error wording are the three submodules beside it.
//!
//! # Entry / exit invariants
//!
//! Entry: a descriptor handed here is one this seam opened and its owner
//! ([`super::Sock`]) still holds; it is never the invalid one.
//!
//! Exit: a failing call answers the `errno` it left, and a descriptor is
//! closed exactly once — an error path that has not yet handed ownership on
//! closes what it opened. Two properties are established at creation rather
//! than assumed: the descriptor is close-on-exec, so a spawned child does not
//! inherit a live connection, and a write to a closed peer reports an error
//! instead of raising `SIGPIPE`, whose default disposition ends the process.

use core::{mem, ptr};

use axle_runtime::coro::RawSocketHandle;

use super::Shutdown;
use crate::native::net::addr::SocketAddr;

mod error;
mod resolve;
mod sockaddr;

pub(in crate::native::net::sys) use error::{
    describe, is_in_progress, is_interrupted, is_not_connected, is_would_block, CONNECTION_RESET,
};
pub(in crate::native::net::sys) use resolve::resolve;

/// `MSG_NOSIGNAL` keeps a write to a closed peer from raising `SIGPIPE`.
/// Apple has no such flag and carries the same guarantee as a socket option
/// instead — see [`open`].
#[cfg(not(target_vendor = "apple"))]
const SEND_FLAGS: libc::c_int = libc::MSG_NOSIGNAL;
#[cfg(target_vendor = "apple")]
const SEND_FLAGS: libc::c_int = 0;

/// This thread's `errno`.
///
/// The accessor is spelled per platform (`__errno_location` on glibc,
/// `__error` elsewhere), which is why it is a function here rather than a
/// value read at each call site.
#[cfg(target_os = "linux")]
pub(super) fn last_error() -> i32 {
    // SAFETY: `__errno_location` answers this thread's own `errno` slot, live
    // for the life of the thread.
    unsafe { *libc::__errno_location() }
}

/// See the Linux arm — `__error` is the same accessor on the BSDs and macOS.
#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn last_error() -> i32 {
    // SAFETY: as the Linux arm.
    unsafe { *libc::__error() }
}

/// Winsock's startup call has no unix counterpart: the socket API is part of
/// libc and needs no initialisation.
pub(super) fn prime() {}

/// Open a blocking TCP socket, close-on-exec, and on Apple with `SIGPIPE`
/// already suppressed.
pub(super) fn open(v6: bool) -> Result<RawSocketHandle, i32> {
    let domain = if v6 { libc::AF_INET6 } else { libc::AF_INET };
    // SAFETY: plain `socket(2)`; the descriptor's ownership passes to the
    // caller, which wraps it in a `Sock` before anything can fail.
    let fd = unsafe { libc::socket(domain, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(last_error());
    }
    // A connection a child process inherits outlives the program that made
    // it and holds the port open; `SOCK_CLOEXEC` would say the same thing in
    // one call but is not spelled the same on every unix.
    set_cloexec(fd);
    #[cfg(target_vendor = "apple")]
    set_flag(fd, libc::SOL_SOCKET, libc::SO_NOSIGPIPE, 1);
    Ok(fd)
}

/// Mark `fd` close-on-exec. Best effort: refusing the whole connection over
/// a descriptor flag would be the worse of the two failures.
fn set_cloexec(fd: RawSocketHandle) {
    // SAFETY: `fd` is a descriptor this module just opened.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags >= 0 {
        // SAFETY: as above; `F_SETFD` takes one int.
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    }
}

/// Set one integer-valued socket option, ignoring the answer.
fn set_flag(fd: RawSocketHandle, level: libc::c_int, name: libc::c_int, value: libc::c_int) {
    // SAFETY: `value` outlives the call and its size is what the option takes.
    unsafe {
        libc::setsockopt(
            fd,
            level,
            name,
            ptr::addr_of!(value).cast(),
            mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

/// Release the descriptor.
pub(super) fn close(fd: RawSocketHandle) {
    // SAFETY: the caller is `Sock::drop`, which owns `fd` and runs once.
    unsafe { libc::close(fd) };
}

/// Start a connection to `addr`.
pub(super) fn connect(fd: RawSocketHandle, addr: &SocketAddr) -> Result<(), i32> {
    let (storage, len) = sockaddr::storage_of(addr);
    // SAFETY: `storage` holds `len` initialised bytes of the family named in
    // its first field, and outlives the call.
    let rc = unsafe { libc::connect(fd, ptr::addr_of!(storage).cast(), len) };
    checked(rc)
}

/// Take `addr` as this socket's local address.
pub(super) fn bind(fd: RawSocketHandle, addr: &SocketAddr) -> Result<(), i32> {
    // A listener that has just closed leaves the port in `TIME_WAIT`; without
    // this a program cannot rebind the port it was itself using a moment ago.
    set_flag(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, 1);
    let (storage, len) = sockaddr::storage_of(addr);
    // SAFETY: as `connect`.
    let rc = unsafe { libc::bind(fd, ptr::addr_of!(storage).cast(), len) };
    checked(rc)
}

/// Start queueing incoming connections.
pub(super) fn listen(fd: RawSocketHandle, backlog: i32) -> Result<(), i32> {
    // SAFETY: `fd` is a bound socket this module owns.
    let rc = unsafe { libc::listen(fd, backlog) };
    checked(rc)
}

/// Take the next queued connection, with the peer's address.
pub(super) fn accept(fd: RawSocketHandle) -> Result<(RawSocketHandle, SocketAddr), i32> {
    // SAFETY: all-zero is a valid `sockaddr_storage` pattern.
    let mut storage: libc::sockaddr_storage = unsafe { mem::zeroed() };
    let mut len = mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: the kernel writes at most `len` bytes into `storage` and
    // updates `len` to what it wrote.
    let peer = unsafe { libc::accept(fd, ptr::addr_of_mut!(storage).cast(), &mut len) };
    if peer < 0 {
        return Err(last_error());
    }
    // An accepted descriptor inherits neither flag reliably across unixes:
    // some carry the listener's non-blocking mode over, none set close-on-
    // exec. Both are stated here, so the socket handed up is the one the
    // caller's own flags describe.
    set_cloexec(peer);
    if let Err(code) = set_nonblocking(peer, false) {
        // SAFETY: `peer` was opened above and has not been handed on.
        unsafe { libc::close(peer) };
        return Err(code);
    }
    match sockaddr::addr_of_storage(&storage) {
        Some(addr) => Ok((peer, addr)),
        None => {
            // SAFETY: as above.
            unsafe { libc::close(peer) };
            Err(libc::EAFNOSUPPORT)
        }
    }
}

/// The address this socket is bound to.
pub(super) fn local_addr(fd: RawSocketHandle) -> Result<SocketAddr, i32> {
    named_addr(fd, libc::getsockname)
}

/// The address of the peer this socket is connected to.
pub(super) fn peer_addr(fd: RawSocketHandle) -> Result<SocketAddr, i32> {
    named_addr(fd, libc::getpeername)
}

/// The shared body of `getsockname` and `getpeername` — the two differ only
/// in which end of the connection they name.
fn named_addr(
    fd: RawSocketHandle,
    query: unsafe extern "C" fn(
        libc::c_int,
        *mut libc::sockaddr,
        *mut libc::socklen_t,
    ) -> libc::c_int,
) -> Result<SocketAddr, i32> {
    // SAFETY: all-zero is a valid `sockaddr_storage` pattern.
    let mut storage: libc::sockaddr_storage = unsafe { mem::zeroed() };
    let mut len = mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: the kernel writes at most `len` bytes into `storage`.
    let rc = unsafe { query(fd, ptr::addr_of_mut!(storage).cast(), &mut len) };
    if rc != 0 {
        return Err(last_error());
    }
    sockaddr::addr_of_storage(&storage).ok_or(libc::EAFNOSUPPORT)
}

/// Read and clear the socket's pending error.
pub(super) fn take_error(fd: RawSocketHandle) -> Result<Option<i32>, i32> {
    let mut code: libc::c_int = 0;
    let mut len = mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `code` is one int and `len` says so; `SO_ERROR` writes exactly
    // that and clears the socket's pending error.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            ptr::addr_of_mut!(code).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(last_error());
    }
    Ok((code != 0).then_some(code))
}

/// Read what has arrived, up to the length of `buf`.
pub(super) fn recv(fd: RawSocketHandle, buf: &mut [u8]) -> Result<usize, i32> {
    // SAFETY: the kernel writes at most `buf.len()` bytes into `buf`, which
    // the caller holds for the duration of the call.
    let read = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
    if read < 0 {
        Err(last_error())
    } else {
        Ok(read as usize)
    }
}

/// Hand `data` to the kernel, answering how much it took.
pub(super) fn send(fd: RawSocketHandle, data: &[u8]) -> Result<usize, i32> {
    // SAFETY: the kernel reads at most `data.len()` bytes from `data`, which
    // the caller holds for the duration of the call.
    let sent = unsafe { libc::send(fd, data.as_ptr().cast(), data.len(), SEND_FLAGS) };
    if sent < 0 {
        Err(last_error())
    } else {
        Ok(sent as usize)
    }
}

/// Close one or both directions without releasing the descriptor.
pub(super) fn shutdown(fd: RawSocketHandle, how: Shutdown) -> Result<(), i32> {
    let how = match how {
        Shutdown::Read => libc::SHUT_RD,
        Shutdown::Write => libc::SHUT_WR,
        Shutdown::Both => libc::SHUT_RDWR,
    };
    // SAFETY: `fd` is a socket this module owns.
    let rc = unsafe { libc::shutdown(fd, how) };
    checked(rc)
}

/// Put the descriptor in non-blocking mode, or take it out of it.
pub(super) fn set_nonblocking(fd: RawSocketHandle, on: bool) -> Result<(), i32> {
    // SAFETY: `F_GETFL` reads the descriptor's status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(last_error());
    }
    let next = if on {
        flags | libc::O_NONBLOCK
    } else {
        flags & !libc::O_NONBLOCK
    };
    // SAFETY: `F_SETFL` takes one int.
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, next) };
    if rc < 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

/// Bound how long a blocking read or write may wait.
pub(super) fn set_timeouts(fd: RawSocketHandle, millis: Option<u32>) -> Result<(), i32> {
    // A zero `timeval` is how the socket layer spells "wait indefinitely",
    // which is the platform default this restores.
    let wait = millis.unwrap_or(0);
    let value = libc::timeval {
        tv_sec: (wait / 1000) as libc::time_t,
        tv_usec: ((wait % 1000) * 1000) as libc::suseconds_t,
    };
    for name in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        // SAFETY: `value` is one `timeval` and the length says so.
        let rc = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                name,
                ptr::addr_of!(value).cast(),
                mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            return Err(last_error());
        }
    }
    Ok(())
}

/// Wait until the socket is writable or `millis` elapses.
pub(super) fn wait_writable(fd: RawSocketHandle, millis: u32) -> Result<bool, i32> {
    let mut watch = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    let wait = i32::try_from(millis).unwrap_or(i32::MAX);
    loop {
        // SAFETY: one `pollfd` is passed and the count says so.
        let ready = unsafe { libc::poll(&mut watch, 1, wait) };
        if ready < 0 {
            let code = last_error();
            if code == libc::EINTR {
                continue;
            }
            return Err(code);
        }
        return Ok(ready > 0);
    }
}

/// Wait until the socket is readable — for a listener, until a connection is
/// queued — or `millis` elapses.
pub(super) fn wait_readable(fd: RawSocketHandle, millis: u32) -> Result<bool, i32> {
    let mut watch = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let wait = i32::try_from(millis).unwrap_or(i32::MAX);
    loop {
        // SAFETY: one `pollfd` is passed and the count says so.
        let ready = unsafe { libc::poll(&mut watch, 1, wait) };
        if ready < 0 {
            let code = last_error();
            if code == libc::EINTR {
                continue;
            }
            return Err(code);
        }
        return Ok(ready > 0);
    }
}

/// The name this machine publishes for itself.
pub(super) fn hostname() -> Option<String> {
    let mut buf = [0u8; super::HOSTNAME_BYTES];
    // SAFETY: the kernel writes at most `buf.len()` bytes into `buf`.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    super::name_of(&buf)
}

/// A zero-or-error call, read as success or the `errno` it left.
fn checked(rc: libc::c_int) -> Result<(), i32> {
    if rc == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}
