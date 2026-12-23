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

use core::{ffi, mem, ptr};

use axle_common::abi;

use crate::coro::types::SlotDrop;
use crate::{diag, frame_pool};

/// Raw heap allocation, aligned to [`frame_pool::FRAME_ALIGN`], that codegen
/// uses to ferry an args struct from a spawn site into the thunk that unpacks
/// it on the task's own stack. A C-stable `std::alloc::alloc`.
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

/// Whether a frame descriptor names a join's collector: the frame of a
/// `Future::all`, which runs no code of the program.
///
/// # Safety
///
/// `drops` addresses `count` descriptor entries, as [`teardown_coro_frame`]
/// takes them.
pub(crate) unsafe fn names_a_join_collector(drops: *const u8, count: i64) -> bool {
    if drops.is_null() || count <= 0 {
        return false;
    }
    // SAFETY: `count > 0`, so the first entry is inside the descriptor. A join
    // frame's collector is its one entry.
    unsafe { read_word(drops, abi::ASYNC_FRAME_DROP_KIND) == abi::ASYNC_DROP_JOIN_STATE }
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

// The teardown stores through word-sized slots of a frame the pool allocated, and
// the descriptor it reads is three words per entry in the order `abi` names.
const _: () = {
    assert!(frame_pool::FRAME_ALIGN.is_multiple_of(mem::align_of::<i64>()));
    assert!(abi::ASYNC_FRAME_DROP_STRIDE == 3 * SLOT as u64);
    assert!(abi::ASYNC_FRAME_DROP_OFFSET == 0);
    assert!(abi::ASYNC_FRAME_DROP_KIND == SLOT as u64);
    assert!(abi::ASYNC_FRAME_DROP_DTOR == 2 * SLOT as u64);
};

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
            let Some(entry_start) = i.checked_mul(abi::ASYNC_FRAME_DROP_STRIDE) else {
                break;
            };
            // SAFETY: `i < count` and the caller guarantees `drops` addresses
            // `count` entries of `ASYNC_FRAME_DROP_STRIDE` bytes, so the entry
            // start stays inside the descriptor.
            let entry = unsafe { drops.add(entry_start as usize) };
            // SAFETY: `entry` addresses a whole entry (above) and the offset
            // field is one of the `ASYNC_FRAME_DROP_*` offsets.
            let off = unsafe { read_word(entry, abi::ASYNC_FRAME_DROP_OFFSET) };
            // A drifted offset outside the frame would free an arbitrary
            // address (`checked_add`, so a huge one cannot wrap past the test);
            // offset 0 is the live state word, and a slot is word-aligned
            // because it is read and written as an `i64`.
            if off <= 0
                || off % SLOT != 0
                || off.checked_add(SLOT).is_none_or(|end| end > frame_size)
            {
                continue;
            }
            // SAFETY: `0 < off`, `off` is a multiple of `SLOT` and
            // `off + SLOT <= frame_size` (checked above), and the frame is a
            // `frame_size`-byte allocation, so the slot is inside it.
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
            entry.add(abi::ASYNC_FRAME_DROP_DTOR as usize) as *const *const ffi::c_void
        )
    };
    if raw.is_null() {
        None
    } else {
        // SAFETY: the pointer is the address of a `__dtor(self)` codegen
        // resolved for this exact class and wrote into the descriptor — the
        // same `extern "C" fn(*mut u8)` crossing every other codegen↔runtime
        // function pointer uses (the resume fn, the spawn thunk).
        Some(unsafe { mem::transmute::<*const ffi::c_void, extern "C" fn(*mut u8)>(raw) })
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
    fn entry(
        offset: i64,
        kind: i64,
        dtor: Option<extern "C" fn(*mut u8)>,
    ) -> [u8; abi::ASYNC_FRAME_DROP_STRIDE as usize] {
        let mut e = [0u8; abi::ASYNC_FRAME_DROP_STRIDE as usize];
        let mut put = |at: u64, word: [u8; mem::size_of::<i64>()]| {
            e[at as usize..at as usize + word.len()].copy_from_slice(&word);
        };
        put(abi::ASYNC_FRAME_DROP_OFFSET, offset.to_ne_bytes());
        put(abi::ASYNC_FRAME_DROP_KIND, kind.to_ne_bytes());
        let d = dtor.map_or(0usize, |f| f as usize);
        put(abi::ASYNC_FRAME_DROP_DTOR, (d as i64).to_ne_bytes());
        e
    }

    /// Frame geometry shared by the tests: the state word, then one pointer slot.
    const STATE_WORD_SLOT: i64 = 0;
    const FIRST_SLOT: i64 = 8;
    const SECOND_SLOT: i64 = 16;
    const ONE_SLOT_FRAME: i64 = 16;
    const TWO_SLOT_FRAME: i64 = 24;
    const TWO_ENTRIES: i64 = 2;
    const THREE_ENTRIES: i64 = 3;
    /// Bytes of the heap payloads the teardown frees after its destructor.
    const PAYLOAD_BYTES: usize = 32;
    /// A pointer the recording release only counts, never follows.
    const ARRAY_POINTER: i64 = 0x5eed;
    /// A kind word no codegen emits.
    const UNKNOWN_KIND: i64 = 4242;
    /// A slot offset far beyond any frame.
    const OFFSET_PAST_FRAME: i64 = 1_000_000;
    /// How far a slot straddling the frame end starts before it: less than the
    /// slot's width, so the slot's tail falls outside.
    const STRADDLE_BYTES: i64 = 4;

    /// A frame holding one live owned object — the mid-suspend cancel. Nothing
    /// else will release it, so the teardown must.
    #[test]
    fn test_teardown_releases_an_owned_field_the_body_never_reached() {
        reset_dtor_calls();
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made and is
        // torn down once; the payload is a real `malloc` block the `Owned` arm
        // frees after the destructor, exactly once.
        unsafe {
            let frame = axle_spawn_args_alloc(ONE_SLOT_FRAME);
            ptr::write_bytes(frame, 0, ONE_SLOT_FRAME as usize);
            // A real allocation, because the `Owned` arm frees it after the
            // destructor: a fabricated address would be a wild free.
            let payload = libc::malloc(PAYLOAD_BYTES) as i64;
            ptr::write_unaligned(frame.add(FIRST_SLOT as usize) as *mut i64, payload);

            let d = entry(FIRST_SLOT, abi::ASYNC_DROP_OWNED, Some(recording_dtor));
            teardown_coro_frame(frame, ONE_SLOT_FRAME, d.as_ptr(), 1);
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
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made, zeroed
        // so every slot is null, and torn down once.
        unsafe {
            let frame = axle_spawn_args_alloc(ONE_SLOT_FRAME);
            ptr::write_bytes(frame, 0, ONE_SLOT_FRAME as usize);
            let d = entry(FIRST_SLOT, abi::ASYNC_DROP_OWNED, Some(recording_dtor));
            teardown_coro_frame(frame, ONE_SLOT_FRAME, d.as_ptr(), 1);
        }
        assert_eq!(dtor_calls(), 0, "a nulled slot holds nothing to release");
    }

    /// An owned array slot is released by the function its entry names, once,
    /// and only while the slot still holds the array: the runtime knows neither
    /// the element walk nor the buffer's tier, so it hands the pointer over and
    /// does nothing else with it.
    #[test]
    fn test_teardown_releases_an_array_slot_through_the_function_its_entry_names() {
        reset_dtor_calls();
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made and is
        // torn down once; the recording release never follows the array pointer.
        unsafe {
            let frame = axle_spawn_args_alloc(TWO_SLOT_FRAME);
            ptr::write_bytes(frame, 0, TWO_SLOT_FRAME as usize);
            // A live array in the first slot; the second was released and nulled
            // by the body, the completion path.
            ptr::write_unaligned(frame.add(FIRST_SLOT as usize) as *mut i64, ARRAY_POINTER);
            let mut d = Vec::new();
            d.extend_from_slice(&entry(
                FIRST_SLOT,
                abi::ASYNC_DROP_ARRAY,
                Some(recording_dtor),
            ));
            d.extend_from_slice(&entry(
                SECOND_SLOT,
                abi::ASYNC_DROP_ARRAY,
                Some(recording_dtor),
            ));
            teardown_coro_frame(frame, TWO_SLOT_FRAME, d.as_ptr(), TWO_ENTRIES);
        }
        assert_eq!(
            dtor_calls(),
            1,
            "a live array is released once and a cleared slot not at all"
        );
    }

    /// An array entry that names no function decodes to the leak-only release.
    #[test]
    fn test_from_abi_array_without_a_function_decodes_to_the_leak_only_release() {
        assert!(matches!(
            SlotDrop::from_abi(abi::ASYNC_DROP_ARRAY, None),
            SlotDrop::Array(None)
        ));
        assert!(matches!(
            SlotDrop::from_abi(abi::ASYNC_DROP_ARRAY, Some(recording_dtor)),
            SlotDrop::Array(Some(_))
        ));
    }

    /// Control: an array entry that names no function leaks the array. Without
    /// the compiler's release there is no way to tell where its buffer starts,
    /// so the teardown must not follow the slot. The slot holds a stack address,
    /// so any free of it aborts the process, and the word it names reads back
    /// unchanged.
    #[test]
    fn test_teardown_control_does_not_follow_an_array_slot_with_no_release_function() {
        const SENTINEL: i64 = 0x7e57;
        let mut word = SENTINEL;
        let word_address = ptr::addr_of_mut!(word);
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made, torn
        // down once; the slot holds the address of a live local that nothing in
        // the teardown may free or write.
        unsafe {
            let frame = axle_spawn_args_alloc(ONE_SLOT_FRAME);
            ptr::write_bytes(frame, 0, ONE_SLOT_FRAME as usize);
            ptr::write_unaligned(
                frame.add(FIRST_SLOT as usize) as *mut i64,
                word_address as i64,
            );
            let d = entry(FIRST_SLOT, abi::ASYNC_DROP_ARRAY, None);
            teardown_coro_frame(frame, ONE_SLOT_FRAME, d.as_ptr(), 1);
        }
        // SAFETY: `word_address` names the live local above.
        let survivor = unsafe { word_address.read_volatile() };
        assert_eq!(survivor, SENTINEL, "the teardown wrote through the slot");
    }

    /// A discriminant this runtime does not know — an older runtime paired
    /// with a newer codegen. It must leak, not dispatch on a number it cannot
    /// interpret.
    #[test]
    fn test_teardown_leaves_an_unknown_kind_alone() {
        reset_dtor_calls();
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made and is
        // torn down once; the slot's fabricated pointer is never followed for an
        // unknown kind.
        unsafe {
            let frame = axle_spawn_args_alloc(ONE_SLOT_FRAME);
            ptr::write_bytes(frame, 0, ONE_SLOT_FRAME as usize);
            ptr::write_unaligned(frame.add(FIRST_SLOT as usize) as *mut i64, ARRAY_POINTER);
            let d = entry(FIRST_SLOT, UNKNOWN_KIND, Some(recording_dtor));
            teardown_coro_frame(frame, ONE_SLOT_FRAME, d.as_ptr(), 1);
        }
        assert_eq!(dtor_calls(), 0);
    }

    #[test]
    fn test_spawn_args_alloc_non_positive_size_returns_null() {
        // SAFETY: a non-positive size is the documented refusal; nothing is
        // allocated or dereferenced.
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
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made and is
        // torn down once; the state word holds a real `malloc` block that a
        // wrongly followed entry would free, and this test frees it once.
        unsafe {
            let frame = axle_spawn_args_alloc(ONE_SLOT_FRAME);
            ptr::write_bytes(frame, 0, ONE_SLOT_FRAME as usize);
            let word = libc::malloc(PAYLOAD_BYTES) as i64;
            ptr::write_unaligned(frame.add(STATE_WORD_SLOT as usize) as *mut i64, word);

            let d = entry(STATE_WORD_SLOT, abi::ASYNC_DROP_OWNED, Some(recording_dtor));
            teardown_coro_frame(frame, ONE_SLOT_FRAME, d.as_ptr(), 1);
            libc::free(word as *mut libc::c_void);
        }
        assert_eq!(dtor_calls(), 0, "the state word is not a payload");
    }

    /// A slot offset that is not a multiple of the word width.
    const MISALIGNED_SLOT: i64 = 9;
    /// A frame wide enough that the misaligned slot still lies inside it.
    const MISALIGNED_FRAME: i64 = 24;

    /// An offset inside the frame but off the word grid would be read and
    /// written as a misaligned `i64`, so it is skipped.
    #[test]
    fn test_teardown_ignores_a_misaligned_slot_offset() {
        reset_dtor_calls();
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made, zeroed
        // apart from a fabricated word the skipped entry must never follow, and
        // torn down once.
        unsafe {
            let frame = axle_spawn_args_alloc(MISALIGNED_FRAME);
            ptr::write_bytes(frame, 0, MISALIGNED_FRAME as usize);
            ptr::write_unaligned(
                frame.add(MISALIGNED_SLOT as usize) as *mut i64,
                ARRAY_POINTER,
            );
            let d = entry(MISALIGNED_SLOT, abi::ASYNC_DROP_ARRAY, Some(recording_dtor));
            teardown_coro_frame(frame, MISALIGNED_FRAME, d.as_ptr(), 1);
        }
        assert_eq!(dtor_calls(), 0);
    }

    /// A drifted descriptor whose offset lands at or after the frame end, or
    /// straddles it, must be skipped, not dereferenced: the release would act on
    /// an arbitrary address. Every offset is out of range, so the teardown
    /// touches none and releases the shell.
    #[test]
    fn test_teardown_ignores_offset_past_frame_end() {
        reset_dtor_calls();
        // SAFETY: the frame is the allocation `axle_spawn_args_alloc` made, zeroed
        // so an erroneously followed slot reads null, and torn down once.
        unsafe {
            let frame = axle_spawn_args_alloc(ONE_SLOT_FRAME);
            assert!(!frame.is_null());
            ptr::write_bytes(frame, 0, ONE_SLOT_FRAME as usize);
            let mut d = Vec::new();
            for off in [
                ONE_SLOT_FRAME,
                ONE_SLOT_FRAME - STRADDLE_BYTES,
                OFFSET_PAST_FRAME,
            ] {
                d.extend_from_slice(&entry(off, abi::ASYNC_DROP_OWNED, Some(recording_dtor)));
            }
            teardown_coro_frame(frame, ONE_SLOT_FRAME, d.as_ptr(), THREE_ENTRIES);
        }
        assert_eq!(dtor_calls(), 0);
    }
}
