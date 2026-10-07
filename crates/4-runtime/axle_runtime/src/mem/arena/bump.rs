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

use std::alloc::{alloc, Layout};
use std::ptr;

use axle_common::lang::exception_name;
use axle_common::limits::ARENA_MARK_COUNT_MASK;

use super::chunk::{align_up, ArenaChunk, ALIGN, CHUNK_SIZE};
use super::state::{with_state, ArenaState};
use crate::marshal;

/// Outcome of a chunk-backed allocation attempt run inside `with_state`.
/// Distinguishes a real OOM — which the entry point must report by
/// raising `IllegalStateException` *after* the arena borrow is released
/// (keeping every `with_state` closure leaf) — from a served pointer
/// (which may itself be null on an internal empty result, carrying no
/// raise).
enum ArenaAlloc {
    Served(*mut u8),
    Oom,
}

impl ArenaAlloc {
    /// Collapse to the returned pointer, raising the OOM exception once —
    /// outside any `with_state` borrow — on the `Oom` arm.
    fn finish(self) -> *mut u8 {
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

fn big_alloc(size: usize) -> *mut u8 {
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

/// Write the live chunk / big-allocation counts back to the codegen-emitted
/// `@axle_arena_chunks_len` / `@axle_arena_bigs_len` thread-local globals so the
/// inlined `mark` (which packs them) and `reset_to_mark` (which compares them)
/// stay in lock-step with the Rust chunk table. Null pointers are skipped —
/// Rust-side callers that don't drive the inlined fast path (tests, fuzz) pass
/// null and read the counts off the state directly.
///
/// # Safety
/// Each non-null pointer must be a valid, aligned, writable `i64`.
pub(super) unsafe fn write_back_counts(
    state: &ArenaState,
    out_chunks_len: *mut i64,
    out_bigs_len: *mut i64,
) {
    if !out_chunks_len.is_null() {
        // SAFETY: caller contract — valid aligned writable i64.
        unsafe {
            *out_chunks_len = state.chunks.len() as i64;
        }
    }
    if !out_bigs_len.is_null() {
        // SAFETY: caller contract — valid aligned writable i64.
        unsafe {
            *out_bigs_len = state.big_allocs.len() as i64;
        }
    }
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
        // Big alloc — bypasses the chunk pool. Leave cursor/base/end
        // unchanged so the next ≤CHUNK_SIZE allocation continues in
        // the active chunk; refresh the count globals so the inlined
        // mark/reset see the new big allocation.
        let served = big_alloc(size_us);
        // SAFETY: top-level entry, no reentrancy; out-pointers per fn contract.
        unsafe {
            with_state(|state| write_back_counts(state, out_chunks_len, out_bigs_len));
        }
        return served;
    }

    // SAFETY: contract documented on fn signature — caller passes
    // addresses of the codegen-emitted thread-local globals. The OOM
    // raise is hoisted out of the closure (`ArenaAlloc::finish`) so the
    // borrow is released first.
    let outcome = unsafe {
        with_state(|state| {
            // Recycle from freelist or allocate fresh. A `None` from
            // `ArenaChunk::new` is a leaf OOM — reported as `Oom` and
            // raised after the borrow drops.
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
            // Reset the legacy per-chunk cursor since this chunk is
            // now backing the inlined fast path; the two cursors must
            // not be desynchronised.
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
            // Refresh the count globals with the chunk just pushed.
            // SAFETY: same caller contract; `state` is the live borrow.
            write_back_counts(state, out_chunks_len, out_bigs_len);

            ArenaAlloc::Served(ptr_ret)
        })
    };
    outcome.finish()
}

/// Legacy single-call allocator — registered as `arena_allocate` in
/// the runtime function table ([`axle_common::abi::RUNTIME_FUNCTIONS`])
/// so the symbol is callable from any context that resolves runtime
/// functions by name (stdlib FFI, test harnesses, future user-visible
/// `arena_allocate(size)` builtin).
///
/// Bumps from a per-chunk cursor stored on [`ArenaChunk`]. Each
/// returned pointer is unique, distinct from every other live
/// allocation. The chunk pool is shared with the inlined-fast-path
/// callers via `state.chunks` / `state.freelist`, so a chunk that
/// was bumping under the legacy path can be recycled by the fast
/// path after `axle_arena_reset` (and vice-versa).
///
/// Returns a 16-byte-aligned pointer. Returns null if `size == 0`.
/// Objects larger than `CHUNK_SIZE` fall back to a direct `alloc`
/// and are tracked for deallocation on the next `axle_arena_reset`.
#[no_mangle]
pub extern "C" fn axle_arena_allocate(size: usize) -> *mut u8 {
    if size == 0 {
        return ptr::null_mut();
    }
    if size > CHUNK_SIZE {
        return big_alloc(size);
    }

    // SAFETY: top-level entry, no reentrancy. The OOM raise is hoisted
    // out of the closure (`ArenaAlloc::finish`) so the borrow drops first.
    let outcome = unsafe {
        with_state(|state| {
            // Try the active chunk's legacy cursor first.
            if let Some(active) = state.chunks.last_mut() {
                if let Some(p) = active.legacy_try_alloc(size) {
                    return ArenaAlloc::Served(p);
                }
            }
            // Active chunk full: recycle from the freelist (or allocate
            // fresh), serve off the fresh chunk, then push it onto the stack.
            if at_mark_capacity(state.chunks.len()) {
                return ArenaAlloc::Oom;
            }
            let mut fresh = match state.freelist.pop() {
                Some(c) => c,
                None => match ArenaChunk::new() {
                    Some(c) => c,
                    None => return ArenaAlloc::Oom,
                },
            };
            fresh.reset_legacy_cursor();
            // A fresh CHUNK_SIZE chunk always serves any ≤CHUNK_SIZE request
            // (`size > CHUNK_SIZE` was routed to `big_alloc` above), so a `None`
            // here is an internal invariant violation, not user-reachable — a
            // null served pointer, no OOM raise.
            let Some(p) = fresh.legacy_try_alloc(size) else {
                return ArenaAlloc::Served(ptr::null_mut());
            };
            state.chunks.push(fresh);
            ArenaAlloc::Served(p)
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
