//! The one per-OS line: a raw socket handle, borrowed as the event queue's
//! source type.
//!
//! # Pipeline role
//!
//! [`super::queue`] is OS-agnostic — `polling` abstracts epoll, kqueue, event
//! ports and IOCP behind one API. What does not abstract is the *handle*: a
//! Unix registration borrows a `RawFd`, a Windows one a `RawSocket`. This file
//! is that difference and nothing else, which is what keeps the seam three
//! functions instead of a reactor per platform.
//!
//! # Entry / exit invariants
//!
//! Entry: `socket` is a handle the caller still owns and has not closed — a
//! closed descriptor may already be reissued to something else, which is what
//! [`add`]'s safety contract forbids.
//!
//! Two mechanisms hold that. A key is released as its operation settles, and a
//! descriptor's registration comes down with its last key, so settle and cancel
//! drop it before the stdlib `Socket` is dropped. And dropping the `Sock` that
//! owns a descriptor reaches [`crate::axle_reactor_disarm`] before it closes
//! the handle, so a future neither awaited nor cancelled — whose key stays
//! armed — leaves no registration naming an abandoned descriptor.
//!
//! Exit: a `Result` whose error the callers deliberately do not read — every
//! failure here means the same thing to them, "nothing watches this handle",
//! and [`super::Watch`] is how they are told.

use polling::{Event, Poller};

use crate::ids::SocketHandle;

/// Register `socket` for the readiness `ev` describes.
///
/// # Safety
///
/// The registration must be dropped — by [`delete`], or with the queue —
/// before `socket` is closed. A queue holding a registration for a closed
/// handle names a descriptor the OS may have reissued to something else.
#[cfg(unix)]
pub(crate) unsafe fn add(poller: &Poller, socket: SocketHandle, ev: Event) -> std::io::Result<()> {
    poller.add(socket.0 as std::os::fd::RawFd, ev)
}

/// Re-point `socket`'s existing registration at `ev`.
#[cfg(unix)]
pub(crate) fn modify(poller: &Poller, socket: SocketHandle, ev: Event) -> std::io::Result<()> {
    // SAFETY: `socket` is live for the call — see the module header.
    poller.modify(
        unsafe { std::os::fd::BorrowedFd::borrow_raw(socket.0 as std::os::fd::RawFd) },
        ev,
    )
}

/// Drop `socket`'s registration. Deleting an absent one is an error the
/// callers read as "there was nothing to drop".
#[cfg(unix)]
pub(crate) fn delete(poller: &Poller, socket: SocketHandle) -> std::io::Result<()> {
    // SAFETY: as `modify`.
    poller.delete(unsafe { std::os::fd::BorrowedFd::borrow_raw(socket.0 as std::os::fd::RawFd) })
}

/// See the Unix arm.
///
/// # Safety
///
/// See the Unix arm.
#[cfg(windows)]
pub(crate) unsafe fn add(poller: &Poller, socket: SocketHandle, ev: Event) -> std::io::Result<()> {
    poller.add(socket.0 as std::os::windows::io::RawSocket, ev)
}

/// See the Unix arm.
#[cfg(windows)]
pub(crate) fn modify(poller: &Poller, socket: SocketHandle, ev: Event) -> std::io::Result<()> {
    // SAFETY: `socket` is live for the call — see the module header.
    poller.modify(
        unsafe {
            std::os::windows::io::BorrowedSocket::borrow_raw(
                socket.0 as std::os::windows::io::RawSocket,
            )
        },
        ev,
    )
}

/// See the Unix arm.
#[cfg(windows)]
pub(crate) fn delete(poller: &Poller, socket: SocketHandle) -> std::io::Result<()> {
    // SAFETY: as `modify`.
    poller.delete(unsafe {
        std::os::windows::io::BorrowedSocket::borrow_raw(
            socket.0 as std::os::windows::io::RawSocket,
        )
    })
}
