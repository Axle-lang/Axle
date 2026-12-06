//! The kernel objects a spawn opens, and the one rule that governs whether a
//! child receives them.
//!
//! Inheritance here is per *handle*, not per descriptor: a handle marked
//! inheritable reaches the child of **any** `CreateProcessW` made with
//! `bInheritHandles`, including one started from another thread. So each pipe
//! is created inheritable and the parent's own end has the flag cleared
//! immediately, in the same function — a parent end that reached the child
//! would keep the pipe open, and a drain that never sees the write side close
//! never returns.
//!
//! Entry: nothing — every value here is created by this module. Exit: an
//! [`Owned`] handle, closed on drop, so an error path returning early between
//! two of these calls leaves nothing open.

use core::mem;
use core::ptr;

use super::ffi::{
    CloseHandle, CreateFileW, CreatePipe, GetLastError, Handle, SecurityAttributes,
    SetHandleInformation, FILE_SHARE_READ_WRITE, GENERIC_READ, HANDLE_FLAG_INHERIT,
    INVALID_HANDLE_VALUE, OPEN_EXISTING,
};
use super::{encode, SpawnRefusal};

/// A kernel object handle this module owns. Closed on drop.
pub(super) struct Owned(Handle);

// SAFETY: a kernel object handle names the object, not a thread: the Win32 calls
// this module makes on it (`TerminateProcess`, `WaitForSingleObject`, reads on a
// pipe end) are valid from any thread, and `CloseHandle` runs once, in `Drop`.
unsafe impl Send for Owned {}
// SAFETY: see the `Send` impl; `raw()` hands out the handle by value and no `&self`
// method mutates the wrapper.
unsafe impl Sync for Owned {}

impl Owned {
    /// Take ownership of `raw`, or `None` when the call that produced it
    /// answered with one of the two values that mean "nothing" — which the
    /// Win32 surface splits between null and [`INVALID_HANDLE_VALUE`]
    /// depending on the call, so both are checked.
    pub(super) fn new(raw: Handle) -> Option<Owned> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Owned(raw))
        }
    }

    /// The raw handle, for one platform call. Not an ownership transfer.
    pub(super) fn raw(&self) -> Handle {
        self.0
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a handle this type owns and closes exactly once,
        // since `Owned` is neither `Copy` nor `Clone`.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// This thread's last Win32 error, as a refusal reports it.
pub(super) fn last_error() -> i32 {
    // SAFETY: reads this thread's last-error word; it takes no argument and
    // returns a plain integer.
    unsafe { GetLastError() as i32 }
}

/// Attributes marking a handle inheritable by the child a `CreateProcessW`
/// with `bInheritHandles` starts.
fn inheritable() -> SecurityAttributes {
    SecurityAttributes {
        length: mem::size_of::<SecurityAttributes>() as u32,
        descriptor: ptr::null_mut(),
        inherit: 1,
    }
}

/// A pipe, as (the parent's read end, the child's write end).
///
/// The read end has its inherit flag cleared before this returns: see the
/// module header for why that cannot be left to the caller.
pub(super) fn pipe() -> Result<(Owned, Owned), SpawnRefusal> {
    let attributes = inheritable();
    let mut read: Handle = ptr::null_mut();
    let mut write: Handle = ptr::null_mut();
    // SAFETY: both out-parameters are live locals the call fills, and
    // `attributes` outlives the call.
    let created = unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) };
    let refusal = || SpawnRefusal::Os {
        step: "pipe",
        code: last_error(),
    };
    if created == 0 {
        return Err(refusal());
    }
    let read = Owned::new(read).ok_or_else(refusal)?;
    let write = Owned::new(write).ok_or_else(refusal)?;
    // SAFETY: `read` is open for the duration of this call; the mask and the
    // flags are passed by value.
    let cleared = unsafe { SetHandleInformation(read.raw(), HANDLE_FLAG_INHERIT, 0) };
    if cleared == 0 {
        return Err(refusal());
    }
    Ok((read, write))
}

/// The null device, inheritable, as the child's standard input.
///
/// A child that reads then sees end-of-file rather than competing with the
/// parent for a terminal neither of them owns alone.
pub(super) fn open_null() -> Result<Owned, SpawnRefusal> {
    let name = encode::wide("NUL").ok_or(SpawnRefusal::Unrepresentable("a path"))?;
    let attributes = inheritable();
    // SAFETY: `name` is a NUL-terminated UTF-16 buffer and `attributes` a live
    // local, both outliving the call; the template handle is optional and null
    // is how that is said.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ_WRITE,
            &attributes,
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    Owned::new(raw).ok_or_else(|| SpawnRefusal::Os {
        step: "stdin",
        code: last_error(),
    })
}
