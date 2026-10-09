//! The storage an in-flight native throw writes into.
//!
//! Entry: [`stash`], called by the throw bridge with a class id and message
//! bytes. Exit: a pointer a `catch e : X` block's field GEPs read, laid out as
//! codegen lays `Exception` out — so the per-thread placeholder and a
//! heap-allocated instance are interchangeable to a reader.
//!
//! Split from [`super::native_throw`], which owns the other question: how a
//! class *name* becomes an id, and what a throw does once its storage is
//! filled.

use std::cell::{RefCell, UnsafeCell};
use std::ffi::CStr;
use std::os::raw::c_char;
use std::{ptr, str};

use axle_common::abi::{EXCEPTION_MESSAGE_FIELD_INDEX, NO_CLASS_ID};
use axle_common::limits;

use super::slot;
use crate::{marshal, string_cache};

/// LLVM-compatible layout of the runtime's `Exception` class
/// (`axle_runtime/axle/lang.axle`). Codegen's `decl_types.rs` builds the user
/// struct as `{ ptr message, i32 __type_id }` under standard C
/// alignment; matching field order + `#[repr(C)]` makes the placeholder
/// bytes interchangeable with a heap-allocated instance from the
/// perspective of field-read GEPs.
#[repr(C)]
pub(super) struct ExceptionPayload {
    pub(super) message: *const c_char,
    pub(super) type_id: i32,
}

// Build-time tripwires for the Rust layout: reordering `ExceptionPayload` fails
// to compile rather than corrupting `e.message` reads. The cross-crate tripwire
// against `axle_runtime/axle/lang.axle`'s `Exception` declaration lives as a comment there
// (Rust cannot see Axle source at const-eval time). LP64-only — codegen lays out
// `{ ptr, i32 }` at offsets {0, 8} on 64-bit, so a 32-bit cross-compile errors.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("axle_runtime requires a 64-bit (LP64) target");

// `message` is field `EXCEPTION_MESSAGE_FIELD_INDEX` (0) — the single
// source codegen's native-throw load also ties to. A reorder that moved
// it would fail this assert here and the matching one in codegen.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(EXCEPTION_MESSAGE_FIELD_INDEX == 0);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, message) == 0);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, type_id) == 8);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ExceptionPayload>() == 16);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::align_of::<ExceptionPayload>() == 8);

// `type_id` is `i32` but `NO_CLASS_ID` is `u32`. The placeholder seeds
// `type_id` with `NO_CLASS_ID as i32` and the dispatch reads the slot
// back as `u32`; pin the round-trip so a future `NO_CLASS_ID` value that
// didn't survive `u32 -> i32 -> u32` (e.g. a positive id > i32::MAX)
// fails to compile rather than aliasing a real class id.
const _: () = assert!(NO_CLASS_ID as i32 as u32 == NO_CLASS_ID);

thread_local! {
    /// Per-thread placeholder for native-thrown exceptions. [`ExceptionPayload`]
    /// carries the layout rationale the two share.
    static PLACEHOLDER: UnsafeCell<ExceptionPayload> = const {
        UnsafeCell::new(ExceptionPayload {
            message: ptr::null(),
            type_id: NO_CLASS_ID as i32, // -1; always overwritten before use
        })
    };

    /// Owned message buffer paired with the placeholder. [`MsgBuf::fill`]
    /// recycles the allocation in place across throws whose message fits
    /// the existing capacity; [`teardown`] releases the last buffer at the
    /// end of the thread body, so at most one heap-allocated message lives
    /// per thread and none leaks.
    ///
    /// No `Drop` on [`MsgBuf`], deliberately: a thread-local whose value
    /// must be dropped makes the compiler emit a TLS teardown callback the
    /// linker keeps as a root, and that root costs every binary its floor
    /// (see [`crate::lazy_slot`]). [`teardown`] releases the buffer at the
    /// end of the thread body instead. The struct is two words, so it
    /// stays in the slot rather than behind a pointer — the throw path
    /// pays no indirection for this.
    static MESSAGE_BUF: RefCell<MsgBuf> = const { RefCell::new(MsgBuf::EMPTY) };
}

/// Owns one length-prefixed exception-message buffer (`[ i64 len | bytes |
/// NUL ]`, pointer at the bytes), recycled in place across throws whose
/// message fits the buffer's existing payload capacity — a tight
/// throw/catch loop that keeps re-throwing a similarly-sized message
/// allocates once instead of once per throw. Returns the buffer to the
/// string-buffer recycler at its base — `STRING_HEADER` bytes before the
/// data pointer — on growth and on thread exit.
///
/// The raw pointer makes `MsgBuf` `!Send` / `!Sync`, which is intentional:
/// it lives only inside the `MESSAGE_BUF` thread-local and must never cross
/// a thread boundary (each thread owns its own buffer).
struct MsgBuf {
    /// Data pointer (first payload byte), or null when unallocated.
    ptr: *mut u8,
    /// Payload capacity in bytes — the length the buffer was originally
    /// allocated for. The physical allocation reserves `cap + 1` bytes
    /// after the header (payload + trailing NUL), so any message with
    /// `len <= cap` is written in place without a fresh `malloc`.
    cap: usize,
}

impl MsgBuf {
    /// The empty, unallocated buffer — the `MESSAGE_BUF` initial state.
    const EMPTY: Self = Self {
        ptr: ptr::null_mut(),
        cap: 0,
    };

    /// Write `message` into this buffer (length header, payload, trailing
    /// NUL), reusing the existing allocation in place when
    /// `message.len() <= self.cap`; otherwise frees it and allocates a
    /// fresh buffer sized exactly to `message.len()`. Returns the data
    /// pointer to hand to the exception placeholder, or null on OOM
    /// during a growth allocation (the placeholder message then reads
    /// back as the empty string — see [`stash`]).
    fn fill(&mut self, message: &[u8]) -> *const c_char {
        if self.ptr.is_null() || message.len() > self.cap {
            self.release();
            // SAFETY: `alloc_string_raw` mallocs header + len + NUL and
            // hands ownership to the caller; `self` becomes that owner.
            let fresh = unsafe { marshal::alloc_string_raw(message) };
            if fresh.is_null() {
                return ptr::null();
            }
            self.ptr = fresh as *mut u8;
            self.cap = message.len();
            return fresh;
        }
        // SAFETY: `self.ptr` is a live `alloc_string_raw`-shaped buffer
        // whose physical payload room is `self.cap + 1` bytes; the guard
        // above established `message.len() <= self.cap`, so the header
        // write, the copy, and the trailing NUL all stay inside it.
        unsafe {
            *(self.ptr.sub(STRING_HEADER) as *mut i64) = message.len() as i64;
            ptr::copy_nonoverlapping(message.as_ptr(), self.ptr, message.len());
            *self.ptr.add(message.len()) = 0;
        }
        self.ptr as *const c_char
    }

    /// Free the current allocation, if any, and reset to the empty state.
    ///
    /// Back to the string-buffer recycler, not to `libc::free`. This buffer
    /// came from `alloc_string_raw`, which takes it from
    /// `axle_string_pool_alloc` — so the two ends must key the same size
    /// class, and the release must reach the same allocator the block was
    /// taken from.
    ///
    /// The size is keyed on `self.cap`, **not** on the length header: `cap` is
    /// the payload the buffer was *allocated* for and a reuse in place never
    /// raises it, so a shorter message leaves a header that understates the
    /// block. Keying on that header would return a large block to a small
    /// class and hand the next caller a `dealloc` layout the allocation never
    /// used.
    fn release(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` is a data pointer from `alloc_string_raw`; the
            // allocation spans `cap + STRING_ALLOC_OVERHEAD` from
            // `ptr - STRING_HEADER` — verbatim the total the pool was asked for,
            // so both ends key one size class.
            unsafe {
                string_cache::axle_string_pool_free(
                    self.ptr.sub(STRING_HEADER),
                    self.cap + STRING_ALLOC_OVERHEAD,
                )
            };
            self.ptr = ptr::null_mut();
            self.cap = 0;
        }
    }
}

/// Return this thread's recycled message buffer to the string pool.
///
/// Called by [`crate::thread_teardown::run`] — the explicit stand-in for
/// the `Drop` [`MsgBuf`] deliberately does not have. A thread that never
/// raised has an empty buffer and this is a no-op.
///
/// This is the one caller of [`MsgBuf::release`] whose position matters: the
/// recycler that block goes back to is still there because
/// `thread_teardown::run` fixes where this runs. `fill`'s growth path reaches
/// the same function from live user code, with no such guarantee — which is
/// why the pool's entry point reaches its cache through `try_with` and falls
/// back to the global allocator rather than requiring the cache to exist.
pub(crate) fn teardown() {
    MESSAGE_BUF.with(|cell| cell.borrow_mut().release());
}

/// One execution context's placeholder and message buffer, parked while
/// another context runs on the thread.
///
/// A `catch e` bound to a native throw holds the placeholder's thread-local
/// *address*, which a parked context and a throwing sibling would share;
/// [`swap_payload`] at every switch gives each context the cell as it left it.
///
/// Living in a task's heap block, it can carry the `Drop` the thread-local
/// deliberately does not: a block dropped with a buffer parked on it frees it.
pub(crate) struct SavedPayload {
    placeholder: ExceptionPayload,
    buf: MsgBuf,
}

impl SavedPayload {
    /// The state of a context that has never thrown.
    pub(crate) const fn empty() -> SavedPayload {
        SavedPayload {
            placeholder: ExceptionPayload {
                message: ptr::null(),
                type_id: NO_CLASS_ID as i32,
            },
            buf: MsgBuf::EMPTY,
        }
    }
}

impl Drop for SavedPayload {
    fn drop(&mut self) {
        self.buf.release();
    }
}

/// Exchange this thread's placeholder and message buffer with `saved`.
///
/// Called on both sides of a context switch with the same `saved`, so a pair
/// of calls is a round trip: the leaving context's state ends up in `saved`
/// and the entering one's in the thread-local cells.
pub(crate) fn swap_payload(saved: &mut SavedPayload) {
    PLACEHOLDER.with(|cell| {
        // SAFETY: thread-local, and no reference to the placeholder is live:
        // its only readers are the field GEPs of the generated code running on
        // this thread, and none runs while the thread is between two contexts.
        unsafe { core::ptr::swap(cell.get(), &mut saved.placeholder) }
    });
    MESSAGE_BUF.with(|cell| core::mem::swap(&mut *cell.borrow_mut(), &mut saved.buf));
}

/// Byte size of the string length header (`marshal::alloc_string_raw`).
const STRING_HEADER: usize = limits::STRING_HEADER_SIZE as usize;

/// What a buffer costs beyond its payload — the header and the trailing NUL.
/// The total this buffer is released for, and therefore the recycler size class
/// it is returned to, so it is read from the shared table rather than added up
/// here (see [`axle_common::limits::STRING_ALLOC_OVERHEAD_BYTES`]).
const STRING_ALLOC_OVERHEAD: usize = limits::STRING_ALLOC_OVERHEAD_BYTES as usize;

/// Fill this thread's placeholder with `message` under `class_id` and hand
/// back its address — the single point every native throw routes through.
///
/// TRIPWIRE: any future Exception subclass carrying an `ArenaRef<T>` field
/// dangles past this point. The throwing function's arena reset fires before
/// any catch reads the exception, so an arena pointer in the payload would
/// point at freed bump space. Heap-promote such a field at throw time, or
/// reject the layout in sema.
///
/// On OOM during a growth allocation the message becomes null and the
/// catch-side `e.message` reads back as the empty string — no crash.
///
/// # Safety
/// Touches this thread's placeholder and message buffer; no outstanding
/// `&`/`&mut` reference to either may exist across the call (the only readers
/// are the LLVM-emitted field GEPs after the throw returns).
pub(super) unsafe fn stash(class_id: u32, message: &[u8]) -> *mut u8 {
    let msg_ptr = MESSAGE_BUF.with(|cell| cell.borrow_mut().fill(message));
    PLACEHOLDER.with(|cell| {
        // SAFETY: thread-local, single-threaded mutation; no outstanding `&`
        // reference, because the only readers are the field GEPs the throw
        // returns into.
        let p = &mut *cell.get();
        p.message = msg_ptr;
        p.type_id = class_id as i32;
        cell.get() as *mut u8
    })
}

/// The `message` an exception object carries — `None` for a null object or a
/// null message. The layout asserts above are what let it read a heap instance
/// and the placeholder alike.
///
/// # Safety
/// `ptr` is an exception object — the placeholder or an instance from codegen's
/// struct malloc — and must outlive the returned slice. The lifetime is free in
/// the signature because a raw pointer carries none: `'a` is the caller's
/// promise, not a bound the compiler checks, so naming one longer than the
/// object lives is exactly the unsoundness this contract forbids.
pub(crate) unsafe fn message_of<'a>(ptr: *const u8) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the caller's contract — `ptr` is a live exception object whose
    // `message` pointer sits at offset 0.
    let message = unsafe { (*(ptr as *const ExceptionPayload)).message };
    if message.is_null() {
        return None;
    }
    // SAFETY: an Axle string's data pointer is NUL-terminated, whether it came
    // from `MsgBuf::fill` or from a codegen string global.
    unsafe { CStr::from_ptr(message) }.to_str().ok()
}

/// Address of this thread's native-throw placeholder cell. A stashed
/// exception pointer equal to this aliases the single per-thread cell —
/// the polling model assumed at most one in-flight throw, but the
/// coroutine scheduler can settle several throwing machines in one pass,
/// so such a pointer must be snapshotted before the next native throw
/// overwrites the cell.
pub(crate) fn placeholder_addr() -> *const u8 {
    PLACEHOLDER.with(|cell| cell.get() as *const u8)
}

/// If the pending exception is this thread's native placeholder, copy its
/// message bytes into an owned buffer so the capture survives a later
/// native throw on the same thread. Returns `None` for a user heap
/// exception object — its pointer is independently owned and needs no
/// snapshot.
///
/// # Safety
/// Reads this thread's exception slot + placeholder; call **before**
/// [`super::slot::axle_take_exception`] clears the slot.
pub(crate) unsafe fn snapshot_if_native() -> Option<Vec<u8>> {
    let cur = slot::current_exception_ptr() as *const u8;
    if !ptr::eq(cur, placeholder_addr()) {
        return None;
    }
    let msg = PLACEHOLDER.with(|cell| (*cell.get()).message);
    if msg.is_null() {
        Some(Vec::new())
    } else {
        // The placeholder message is always NUL-terminated (written by
        // `alloc_string_raw`), and exception messages carry no interior
        // NUL, so the C-string view recovers the exact bytes.
        Some(CStr::from_ptr(msg).to_bytes().to_vec())
    }
}
