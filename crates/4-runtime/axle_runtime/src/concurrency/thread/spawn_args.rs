//! The block that crosses the C-ABI boundary — a spawn's argument struct and
//! a coroutine's frame.
//!
//! Entry: codegen calls [`axle_spawn_args_alloc`] at a spawn or an `async fn`
//! entry and writes through the block immediately, so this module never hands
//! back a null on a positive size — it aborts instead. Exit: the block returns
//! through [`axle_spawn_args_free`], or through [`teardown_coro_frame`] for a
//! frame that carries a drop descriptor, which releases those slots first. Both
//! delegate to [`crate::frame_pool`], so a tight spawn/join loop recycles rather
//! than calling the allocator.
//!
//! Separate from `thread`: the thread world decides *who runs*, this module
//! only owns the memory the two sides pass through, and a coroutine frame
//! never involves a thread at all.

use std::{mem, os::raw, ptr};

use axle_common::abi;

use crate::coro::types::SlotDrop;
use crate::{diag, frame_pool};

/// 8-byte-aligned raw heap allocation used by the codegen to ferry
/// an args struct from a spawn site into the thunk that unpacks it on the
/// task's own stack. Mirror
/// of `std::alloc::alloc` with a C-stable signature.
///
/// # Safety
///
/// `size` must be `> 0`. Returned pointer must be freed exactly once
/// via [`axle_spawn_args_free`] with the same `size`.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_args_alloc(size: i64) -> *mut u8 {
    if size <= 0 {
        return ptr::null_mut();
    }
    // SAFETY: `size > 0` (checked); the pool hands back a block of
    // exactly `size` bytes, recycling a thread-local parked one when
    // available and falling through to `std::alloc` otherwise.
    let p = frame_pool::alloc(size as usize);
    if p.is_null() {
        // Codegen writes through the block at once: abort rather than hand back
        // a null to segfault on.
        diag::abort_with_diag(format_args!(
            "out of memory allocating a {size}-byte coroutine/spawn frame"
        ));
    }
    p
}

/// Pair of [`axle_spawn_args_alloc`]. `size` must match the original alloc.
///
/// # Safety
///
/// `ptr` must have been returned by [`axle_spawn_args_alloc`] with the same
/// `size`, and must not have been freed already. Null pointers are a
/// no-op.
#[no_mangle]
pub unsafe extern "C" fn axle_spawn_args_free(ptr: *mut u8, size: i64) {
    if ptr.is_null() || size <= 0 {
        return;
    }
    // SAFETY: `ptr` came from `axle_spawn_args_alloc` (→ the pool) with
    // this exact `size`; the caller relinquishes ownership. The pool
    // parks it for reuse or releases it when its bucket is full.
    frame_pool::free(ptr, size as usize);
}

/// The width of one descriptor-named frame slot: a pointer, or the `i64` a
/// scalar result is widened to.
const SLOT: i64 = mem::size_of::<i64>() as i64;

/// Tear down a finished or cancelled coroutine frame: release every owned
/// field it still holds, then release the shell. The single teardown path —
/// shared by completion, exception, and cancellation — so an owned payload
/// built in an `async fn` is never leaked and the order is fixed in one place.
///
/// `drops` is codegen's descriptor: `count` entries of
/// `{ i64 byte_offset; i64 kind; ptr dtor }`, laid out by
/// [`axle_common::abi`]'s `ASYNC_FRAME_DROP_*`. Each names a frame slot holding
/// a pointer and the release that pointer needs.
///
/// It releases exactly what is left. Codegen nulls each slot at frame creation
/// and sema nulls it again at the release the body performs, so a completed
/// coroutine arrives with those slots null; a cancelled one arrives with its
/// payloads in place. Every primitive is null-safe, so neither path has to say
/// which it is.
///
/// # Safety
/// `frame`/`frame_size` came from `axle_spawn_args_alloc`; `drops`/`count` are
/// the codegen descriptor for this frame. Run exactly once per frame.
pub(crate) unsafe fn teardown_coro_frame(
    frame: *mut u8,
    frame_size: i64,
    drops: *const u8,
    count: i64,
) {
    if !frame.is_null() && !drops.is_null() && count > 0 {
        for i in 0..count as u64 {
            // SAFETY: `i < count` and the caller guarantees `drops` addresses
            // `count` entries of `ASYNC_FRAME_DROP_STRIDE` bytes, so the entry
            // start stays inside the descriptor.
            let entry = unsafe { drops.add((i * abi::ASYNC_FRAME_DROP_STRIDE) as usize) };
            // SAFETY: `entry` addresses a whole entry (above) and the offset
            // field is one of the `ASYNC_FRAME_DROP_*` offsets.
            let off = unsafe { read_word(entry, abi::ASYNC_FRAME_DROP_OFFSET) };
            // A drifted offset outside the frame would free an arbitrary
            // address (`checked_add`, so a huge one cannot wrap past the test);
            // offset 0 is the live state word.
            if off <= 0 || off.checked_add(SLOT).is_none_or(|end| end > frame_size) {
                continue;
            }
            // SAFETY: `0 < off` and `off + SLOT <= frame_size` (checked above),
            // and the frame is a `frame_size`-byte allocation, so the slot is
            // inside it.
            let slot = unsafe { frame.add(off as usize) } as *mut i64;
            // SAFETY: as for `off` above.
            let kind = unsafe { read_word(entry, abi::ASYNC_FRAME_DROP_KIND) };
            // SAFETY: as for `off` above; the dtor field is a whole entry word.
            let dtor = unsafe { read_dtor(entry) };
            // SAFETY: `slot` is in-bounds and 8-byte aligned by the frame's
            // 8-aligned allocation and codegen's word-sized slots; its content
            // is null or the payload the descriptor's kind names, released here
            // exactly once and nulled straight after.
            unsafe {
                SlotDrop::from_abi(kind, dtor).release(*slot);
                *slot = 0;
            }
        }
    }
    axle_spawn_args_free(frame, frame_size);
}

/// One `i64` field of a descriptor entry.
///
/// Read unaligned: the descriptor is a constant codegen laid out, and this
/// walks it as bytes rather than as a Rust type, so nothing here may assume
/// the entry start is `i64`-aligned.
///
/// # Safety
/// `entry` must address an entry of at least [`abi::ASYNC_FRAME_DROP_STRIDE`]
/// readable bytes, and `field` must be one of the `ASYNC_FRAME_DROP_*` offsets.
unsafe fn read_word(entry: *const u8, field: u64) -> i64 {
    // SAFETY: the caller's contract — `entry` addresses a whole entry and
    // `field` is one of its word offsets, so eight bytes are readable; the read
    // is unaligned, so no alignment is assumed.
    unsafe { ptr::read_unaligned(entry.add(field as usize) as *const i64) }
}

/// The class destructor an entry carries, `None` when the entry's dtor
/// pointer is null — a drop whose release needs no class `__dtor`.
///
/// # Safety
/// As [`read_word`].
unsafe fn read_dtor(entry: *const u8) -> Option<extern "C" fn(*mut u8)> {
    // SAFETY: the caller's contract — `entry` addresses a whole entry, whose
    // dtor word sits at `ASYNC_FRAME_DROP_DTOR`; unaligned read, as in
    // `read_word`.
    let raw = unsafe {
        ptr::read_unaligned(
            entry.add(abi::ASYNC_FRAME_DROP_DTOR as usize) as *const *const raw::c_void
        )
    };
    if raw.is_null() {
        None
    } else {
        // SAFETY: the pointer is the address of a `__dtor(self)` codegen
        // resolved for this exact class and wrote into the descriptor — the
        // same `extern "C" fn(*mut u8)` crossing every other codegen↔runtime
        // function pointer uses (the resume fn, the spawn thunk).
        Some(unsafe { mem::transmute::<*const raw::c_void, extern "C" fn(*mut u8)>(raw) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::Cell;

    thread_local! {
        /// How many times [`recording_dtor`] ran on this thread. The teardown's
        /// whole job is to call it exactly as often as there is a payload left,
        /// so counting is the assertion.
        ///
        /// Thread-local, because the destructor runs on whichever thread calls
        /// the teardown while the harness runs these tests concurrently against
        /// one process: a single counter is shared state, and the assertion
        /// would then read a count belonging to another test's frame.
        static DTOR_CALLS: Cell<usize> = const { Cell::new(0) };
    }

    extern "C" fn recording_dtor(_: *mut u8) {
        DTOR_CALLS.with(|calls| calls.set(calls.get() + 1));
    }

    /// The count this thread has accumulated, for an assertion.
    fn dtor_calls() -> usize {
        DTOR_CALLS.with(Cell::get)
    }

    /// Starts this thread's count at zero, so the assertion that follows reads
    /// only what this test's own teardown caused.
    fn reset_dtor_calls() {
        DTOR_CALLS.with(|calls| calls.set(0));
    }

    /// One descriptor entry, laid out as codegen writes it.
    fn entry(offset: i64, kind: i64, dtor: Option<extern "C" fn(*mut u8)>) -> [u8; 24] {
        let mut e = [0u8; 24];
        e[0..8].copy_from_slice(&offset.to_ne_bytes());
        e[8..16].copy_from_slice(&kind.to_ne_bytes());
        let d = dtor.map_or(0usize, |f| f as usize);
        e[16..24].copy_from_slice(&d.to_ne_bytes());
        e
    }

    /// A frame holding one live owned object — the mid-suspend cancel. Nothing
    /// else will release it, so the teardown must.
    #[test]
    fn test_teardown_releases_an_owned_field_the_body_never_reached() {
        reset_dtor_calls();
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            ptr::write_bytes(frame, 0, frame_size as usize);
            // A real allocation, because the `Owned` arm frees it after the
            // destructor: a fabricated address would be a wild free.
            let payload = libc::malloc(32) as i64;
            ptr::write_unaligned(frame.add(8) as *mut i64, payload);

            let d = entry(8, abi::ASYNC_DROP_OWNED, Some(recording_dtor));
            teardown_coro_frame(frame, frame_size, d.as_ptr(), 1);
        }
        assert_eq!(
            dtor_calls(),
            1,
            "a payload still in the frame must be destructed exactly once"
        );
    }

    /// The same frame and the same descriptor after the body released the
    /// field and nulled it — the completion path. Walking the descriptor must
    /// find nothing, which is what keeps the shared teardown from being a
    /// double free.
    #[test]
    fn test_teardown_releases_nothing_for_a_field_the_body_already_nulled() {
        reset_dtor_calls();
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            ptr::write_bytes(frame, 0, frame_size as usize);
            let d = entry(8, abi::ASYNC_DROP_OWNED, Some(recording_dtor));
            teardown_coro_frame(frame, frame_size, d.as_ptr(), 1);
        }
        assert_eq!(dtor_calls(), 0, "a nulled slot holds nothing to release");
    }

    /// A discriminant this runtime does not know — an older runtime paired
    /// with a newer codegen. It must leak, not dispatch on a number it cannot
    /// interpret.
    #[test]
    fn test_teardown_leaves_an_unknown_kind_alone() {
        reset_dtor_calls();
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            ptr::write_bytes(frame, 0, frame_size as usize);
            ptr::write_unaligned(frame.add(8) as *mut i64, 0x5eed);
            let d = entry(8, 4242, Some(recording_dtor));
            teardown_coro_frame(frame, frame_size, d.as_ptr(), 1);
        }
        assert_eq!(dtor_calls(), 0);
    }

    #[test]
    fn raw_alloc_zero_size_returns_null() {
        unsafe {
            assert!(axle_spawn_args_alloc(0).is_null());
            assert!(axle_spawn_args_alloc(-1).is_null());
        }
    }

    /// An entry naming offset 0 addresses the state word the resume function
    /// reads, so its content must never be released as a payload.
    #[test]
    fn test_teardown_refuses_the_state_word_offset() {
        reset_dtor_calls();
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            ptr::write_bytes(frame, 0, frame_size as usize);
            // A real allocation, because a wrongly-followed entry would free it.
            let word = libc::malloc(32) as i64;
            ptr::write_unaligned(frame as *mut i64, word);

            let d = entry(0, abi::ASYNC_DROP_OWNED, Some(recording_dtor));
            teardown_coro_frame(frame, frame_size, d.as_ptr(), 1);
            libc::free(word as *mut libc::c_void);
        }
        assert_eq!(dtor_calls(), 0, "the state word is not a payload");
    }

    #[test]
    fn test_teardown_ignores_offset_past_frame_end() {
        // A drifted descriptor whose offset lands at/after the frame end (or
        // straddles it) must be skipped, not dereferenced — otherwise the
        // release acts on an arbitrary address. Every offset here is out of
        // range, so the teardown touches none and releases the shell.
        reset_dtor_calls();
        unsafe {
            let frame_size = 16i64;
            let frame = axle_spawn_args_alloc(frame_size);
            assert!(!frame.is_null());
            // Zero the frame so an erroneously-followed slot reads null (a
            // benign release) rather than garbage — keeps the test about the
            // bound, not about heap contents.
            ptr::write_bytes(frame, 0, frame_size as usize);
            // off == frame_size: slot fully past the end.
            // off == frame_size - 4: slot (8 bytes) straddles the end.
            // off way past the end: clearly out of bounds.
            let mut d = Vec::new();
            for off in [frame_size, frame_size - 4, 1_000_000] {
                d.extend_from_slice(&entry(off, abi::ASYNC_DROP_OWNED, Some(recording_dtor)));
            }
            // Must not panic, segfault, or release out-of-bounds; it only
            // releases the frame shell.
            teardown_coro_frame(frame, frame_size, d.as_ptr(), 3);
        }
        assert_eq!(dtor_calls(), 0);
    }
}
