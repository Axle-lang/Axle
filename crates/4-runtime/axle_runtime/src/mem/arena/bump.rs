//! Handing out arena bytes: the bump pointer, and the two ways a request that
//! does not fit the active chunk is served.
//!
//! # Pipeline role
//!
//! Codegen inlines the fast path — compare a cursor against a chunk end, bump,
//! store — and calls in here only when that comparison fails. So every
//! function in this file is a *slow* path by construction, and the shapes it
//! answers with are: a fresh chunk taken from [`super::state`]'s freelist, or
//! a standalone allocation for a request larger than a chunk.
//!
//! # Entry / exit invariants
//!
//! Entry: a top-level `extern "C"` call, so [`super::state::with_state`]'s
//! single-mutator rule holds. Exit: a served pointer, or a raise — and the
//! raise happens **after** the state borrow is released, which is what
//! [`ArenaAlloc`] exists to sequence. Nothing here runs user code, so nothing
//! here can re-enter the arena.

use alloc::alloc::{alloc, Layout};
use core::ptr;

use axle_common::lang::exception_name;
use axle_common::limits::ARENA_MARK_COUNT_MASK;

use super::chunk::{align_up, ArenaChunk, ALIGN, CHUNK_SIZE};
use super::state::with_state;
use crate::marshal;

/// Outcome of a chunk-backed allocation attempt run inside `with_state`.
/// An OOM is raised as `IllegalStateException` only *after* the arena borrow is
/// released, which keeps every `with_state` closure a leaf.
pub(super) enum ArenaAlloc {
    Served(*mut u8),
    Oom,
}

impl ArenaAlloc {
    /// The served pointer, or null after raising the OOM exception once.
    pub(super) fn finish(self) -> *mut u8 {
        match self {
            ArenaAlloc::Served(p) => p,
            ArenaAlloc::Oom => {
                marshal::raise(
                    exception_name::ILLEGAL_STATE,
                    "arena: out of memory allocating chunk",
                );
                ptr::null_mut()
            }
        }
    }
}

pub(super) fn big_alloc(size: usize) -> *mut u8 {
    let Ok(layout) = Layout::from_size_align(size, ALIGN) else {
        marshal::raise(
            exception_name::ILLEGAL_STATE,
            "arena: invalid big-alloc layout",
        );
        return ptr::null_mut();
    };
    // SAFETY: top-level entry, no reentrancy.
    if unsafe { with_state(|state| at_mark_capacity(state.big_allocs.len())) } {
        marshal::raise(
            exception_name::ILLEGAL_STATE,
            "arena: too many live big allocations",
        );
        return ptr::null_mut();
    }
    // SAFETY: layout is non-zero.
    let ptr = unsafe { alloc(layout) };
    if ptr.is_null() {
        marshal::raise(
            exception_name::ILLEGAL_STATE,
            "arena: out of memory (big alloc)",
        );
        return ptr::null_mut();
    }
    // SAFETY: top-level entry, no reentrancy.
    unsafe {
        with_state(|state| state.big_allocs.push((ptr, layout)));
    }
    ptr
}

/// Whether a table of `len` entries is at the most a packed mark can name.
///
/// A mark stores the chunk and big-allocation counts in 16 bits each, so a
/// table longer than that cannot be rewound to: the mark would name too few
/// entries and the rewind would pop and free ones that predate it. The runtime
/// therefore refuses to grow past the field, which turns a silent
/// use-after-free into an out-of-memory.
pub(super) fn at_mark_capacity(len: usize) -> bool {
    len as u64 >= ARENA_MARK_COUNT_MASK
}

/// Slow-path arena allocation, called by the IR fast-path when the
/// active chunk doesn't have room (or hasn't been initialised yet).
///
/// # Arguments
/// * `size` — requested allocation size in bytes (`u64` to match the
///   `i64` parameter declared on the LLVM side — ABI-explicit so
///   the contract is identical on 32-bit and 64-bit targets)
/// * `out_cursor` — pointer to the LLVM `@axle_arena_cursor` global;
///   the slow path writes back the new cursor (bytes used after this
///   allocation in the active chunk)
/// * `out_base` — pointer to `@axle_arena_chunk_base`; the slow path
///   writes the address of the chunk this allocation came from
/// * `out_end` — pointer to `@axle_arena_chunk_end`; the slow path
///   writes `chunk_base + CHUNK_SIZE`
/// * `out_chunks_len` / `out_bigs_len` — pointers to
///   `@axle_arena_chunks_len` / `@axle_arena_bigs_len`; the slow path
///   writes the live `chunks.len()` / `big_allocs.len()` so the inlined
///   `mark` / `reset_to_mark` read them without an FFI call
///
/// For `size > CHUNK_SIZE` the chunk pool is bypassed: a fresh
/// `alloc` block is returned and the active chunk's cursor / base /
/// end are left untouched (the next small alloc resumes bumping in
/// the previous chunk). The big-alloc count global is still refreshed.
///
/// # Safety
///
/// `out_cursor` / `out_base` / `out_end` / `out_chunks_len` /
/// `out_bigs_len` must be valid, aligned pointers to their respective
/// types. Codegen passes the addresses of the thread-local globals so
/// the alignment + validity preconditions are trivially met. The
/// pointers must point at distinct storage — the slow path writes each
/// unconditionally and aliasing would produce torn values.
#[no_mangle]
pub unsafe extern "C" fn axle_arena_alloc_slow(
    size: u64,
    out_cursor: *mut i64,
    out_base: *mut *mut u8,
    out_end: *mut i64,
    out_chunks_len: *mut i64,
    out_bigs_len: *mut i64,
) -> *mut u8 {
    if size == 0 {
        return ptr::null_mut();
    }
    let size_us = size as usize;
    if size_us > CHUNK_SIZE {
        // Cursor/base/end stay put so the next small allocation continues in
        // the active chunk; the counts refresh so the inlined mark sees the big one.
        let served = big_alloc(size_us);
        // SAFETY: top-level entry, no reentrancy; out-pointers per fn contract.
        unsafe {
            with_state(|state| state.write_back_counts(out_chunks_len, out_bigs_len));
        }
        return served;
    }

    // SAFETY: caller passes the addresses of the codegen-emitted globals (see
    // fn doc). The OOM raise leaves the closure via `ArenaAlloc::finish`.
    let outcome = unsafe {
        with_state(|state| {
            if at_mark_capacity(state.chunks.len()) {
                return ArenaAlloc::Oom;
            }
            let mut chunk = match state.freelist.pop() {
                Some(c) => c,
                None => match ArenaChunk::new() {
                    Some(c) => c,
                    None => return ArenaAlloc::Oom,
                },
            };
            // This chunk now backs the inlined fast path; the two cursors must
            // not desynchronise.
            chunk.reset_legacy_cursor();
            let base = chunk.ptr;
            state.chunks.push(chunk);

            // Bump from cursor=0 in the fresh chunk.
            let aligned = align_up(0, ALIGN);
            let new_cursor = aligned + size_us;
            // SAFETY: `aligned + size_us <= CHUNK_SIZE` because
            // `size_us <= CHUNK_SIZE` was checked above. The pointer
            // stays within the chunk's allocation.
            let ptr_ret = base.add(aligned);

            // SAFETY: caller passes addresses of distinct thread-local
            // globals (see fn doc).
            *out_cursor = new_cursor as i64;
            *out_base = base;
            *out_end = CHUNK_SIZE as i64;
            // SAFETY: same caller contract; `state` is the live borrow.
            state.write_back_counts(out_chunks_len, out_bigs_len);

            ArenaAlloc::Served(ptr_ret)
        })
    };
    outcome.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table may grow until a mark can still name its length exactly: 65 534
    /// entries may take one more, 65 535 may not.
    #[test]
    fn test_at_mark_capacity_refuses_the_entry_a_mark_could_not_name() {
        assert!(!at_mark_capacity(0));
        assert!(!at_mark_capacity(ARENA_MARK_COUNT_MASK as usize - 1));
        assert!(at_mark_capacity(ARENA_MARK_COUNT_MASK as usize));
        assert!(at_mark_capacity(ARENA_MARK_COUNT_MASK as usize + 1));
    }
}
