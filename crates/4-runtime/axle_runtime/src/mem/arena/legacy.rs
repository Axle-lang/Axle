//! The whole-pool entry points no compiled program calls: a per-chunk bump
//! allocator and the release of every chunk at once.
//!
//! # Pipeline role
//!
//! Codegen inlines the fast path and rewinds a frame to its own mark
//! ([`super::axle_arena_reset_to_mark`]); neither reaches this file. What is
//! here serves Rust-side callers that own a thread's whole arena (tests, fuzz
//! harnesses) and the symbols the runtime table still lists.
//!
//! # Entry / exit invariants
//!
//! Entry: a top-level `extern "C"` call, so [`super::state::with_state`]'s
//! single-mutator rule holds. Exit: the chunk pool and the inlined fast-path
//! globals agree — [`axle_arena_reset`] zeroes the globals it is handed, and
//! [`axle_arena_allocate`] bumps a cursor the fast path never reads.

use core::ptr;
use std::alloc::dealloc;

use super::bump::{at_mark_capacity, big_alloc, ArenaAlloc};
use super::chunk::{ArenaChunk, CHUNK_SIZE, MAX_FREELIST_CHUNKS};
use super::state::with_state;

/// Reset the arena, returning **all** chunks to the freelist.
///
/// All previously-returned pointers become dangling after this call.
///
/// **This is a whole-pool release and codegen never emits it.** An
/// arena frame rewinds to its own [`axle_arena_mark`] via
/// [`axle_arena_reset_to_mark`]; the pool is shared by every live
/// frame on the thread, so releasing it from one frame reclaims the
/// arena objects the frames below it still hold. The entry point
/// exists for a Rust-side caller that owns the whole thread's arena
/// (teardown, tests, fuzz harnesses) and can prove no Axle frame is
/// live.
///
/// # Arguments
/// * `out_cursor` / `out_base` / `out_end` — addresses of the LLVM
///   `@axle_arena_cursor` / `@axle_arena_chunk_base` /
///   `@axle_arena_chunk_end` thread-local globals. The function
///   zeroes them so the next inlined-fast-path allocation falls
///   through to [`axle_arena_alloc_slow`] and picks up a freshly
///   recycled chunk. Pass null to skip — Rust-side callers (tests,
///   stdlib native code that doesn't touch the inlined path) pass
///   null and the function only resets the Rust chunk pool.
///
/// **DESIGN INVARIANT:** any caller in a process that has emitted an
/// inlined `ArenaAlloc` fast-path **must** pass the global addresses.
/// Bypassing them leaves a stale cursor → use-after-free on the next
/// allocation.
///
/// # Safety
/// Each non-null output pointer must be a valid, aligned pointer to
/// its respective type. The three pointers must point at distinct
/// storage.
#[no_mangle]
pub unsafe extern "C" fn axle_arena_reset(
    out_cursor: *mut i64,
    out_base: *mut *mut u8,
    out_end: *mut i64,
) {
    // SAFETY: top-level entry, no reentrancy.
    unsafe {
        with_state(|state| {
            // Rewind each recycled chunk and cap the freelist so an
            // alloc/reset loop cannot pin unbounded memory; the rest drop,
            // their backing buffer deallocated by `ArenaChunk::drop`.
            while let Some(mut chunk) = state.chunks.pop() {
                if state.freelist.len() < MAX_FREELIST_CHUNKS {
                    chunk.reset_legacy_cursor();
                    state.freelist.push(chunk);
                }
                // else: chunk drops here, dealloc fires automatically.
            }
            // Free big allocations.
            for (ptr, layout) in state.big_allocs.drain(..) {
                // SAFETY: ptr + layout were produced by `alloc` in `big_alloc`.
                dealloc(ptr, layout);
            }
        });
        // Clear the inlined-fast-path globals so the next
        // allocation cannot bump into a now-recycled chunk. Skipped
        // when the caller passes null (Rust-side test harness etc.).
        if !out_cursor.is_null() {
            // SAFETY: caller contract — valid aligned writable i64.
            *out_cursor = 0;
        }
        if !out_base.is_null() {
            // SAFETY: caller contract — valid aligned writable ptr.
            *out_base = ptr::null_mut();
        }
        if !out_end.is_null() {
            // SAFETY: caller contract — valid aligned writable i64.
            *out_end = 0;
        }
    }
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
            // here is an internal invariant violation, not user-reachable. It is
            // answered as an exhausted arena: a null served as success would be
            // dereferenced by a caller that polls only for a raised exception.
            let Some(p) = fresh.legacy_try_alloc(size) else {
                return ArenaAlloc::Oom;
            };
            state.chunks.push(fresh);
            ArenaAlloc::Served(p)
        })
    };
    outcome.finish()
}
