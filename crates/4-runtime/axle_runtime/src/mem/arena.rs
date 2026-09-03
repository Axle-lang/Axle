//! Thread-local bump allocator for arena-scoped objects.
//!
//! # Design
//!
//! The allocation fast path (chunk has room), the mark, and the reset are
//! all **inlined directly into the caller's LLVM IR** by
//! `axle_codegen::hir_codegen::alloc::arena_inline`. The runtime is entered
//! only on cold edges — a full chunk ([`axle_arena_alloc_slow`]) or a
//! rewind that must free chunks/bigs pushed since the mark
//! ([`axle_arena_reset_to_mark`]). Each such call takes pointers to the
//! thread-local LLVM globals and writes them back itself, so the chunk pool
//! and the globals never desynchronise.
//!
//! Codegen reads / writes five thread-local LLVM globals:
//!
//! - `@axle_arena_cursor   : i64`  — byte **offset** used in the active chunk
//! - `@axle_arena_chunk_base : ptr` — start **address** of the active chunk
//! - `@axle_arena_chunk_end : i64` — `CHUNK_SIZE`, the byte-**offset** cap
//!   the cursor is checked against (NOT an address; the pointer is formed
//!   `base + offset`). `axle_arena_alloc_slow` and `axle_arena_reset_to_mark`
//!   must both write this offset semantics.
//! - `@axle_arena_chunks_len : i64` — live `chunks.len()`; the inlined mark
//!   packs it, the inlined reset compares it to decide fast-vs-slow.
//! - `@axle_arena_bigs_len : i64` — live `big_allocs.len()`, the mark's
//!   second packed field.
//!
//! Each `ArenaAlloc` lowers to four LLVM instructions plus a branch:
//!
//! ```text
//! cur     = load @axle_arena_cursor
//! aligned = (cur + ALIGN-1) & ~(ALIGN-1)
//! new_cur = aligned + sizeof(T)
//! end     = load @axle_arena_chunk_end
//! fits    = new_cur <= end
//! ```
//!
//! When `fits` → store the new cursor and return `chunk_base + aligned`.
//! When `!fits` → call into [`axle_arena_alloc_slow`] (this file)
//! which pops a chunk from the freelist (or `alloc`s a fresh one),
//! pushes it to `chunks`, and writes back the new cursor / base / end
//! via output pointers the caller supplied.
//!
//! Big allocations (size > [`CHUNK_SIZE`]) bypass the pool entirely;
//! the slow path returns a fresh `alloc` block and leaves the
//! cursor / base / end globals untouched (so the active chunk keeps
//! its bump position).
//!
//! # Lifetime model
//!
//! An `ArenaRef<T>` is bound to the **function-level arena scope**
//! in which it was allocated. It does not survive that function: an
//! arena-using frame snapshots the bump position it inherited with
//! [`axle_arena_mark`] in its entry block, and [`axle_arena_reset_to_mark`]
//! rewinds to exactly that snapshot at every clean exit (return /
//! tail) and every unwind exit.
//!
//! Rewinding — rather than releasing the whole pool — is what makes
//! the tier composable. One thread-local pool is shared by every live
//! frame, so a callee that freed all chunks would reclaim the arena
//! objects its caller is still holding. A frame therefore returns the
//! allocator to the state it found it in, and nothing else.
//!
//! Returning an `ArenaRef` to a caller is rejected by sema
//! (`hir_passes/escape/arena/`): the allocation is promoted to a heap
//! allocation, or — when promotion would change observable semantics
//! — surfaced as an explicit escape error. Codegen never has to deal
//! with cross-function arena pointers.
//!
//! Rust still owns the bookkeeping side (`chunks` vec, `freelist`,
//! `big_allocs`) — those live in a thread-local `UnsafeCell`. TLS
//! is single-threaded by construction, so the `UnsafeCell` is fine
//! and skips the `RefCell` runtime borrow check on every hot-path
//! call.
//!
//! # Safety
//!
//! All `unsafe` blocks operate on memory that was allocated through
//! `std::alloc::{alloc, dealloc}` with the corresponding `Layout`.
//! Pointer arithmetic stays within the bounds of each chunk's
//! allocation. The `UnsafeCell` access is sound because TLS
//! guarantees a single mutator per thread.

use axle_common::limits::{
    ARENA_MARK_BIGS_SHIFT, ARENA_MARK_CHUNKS_SHIFT, ARENA_MARK_COUNT_MASK, ARENA_MARK_CURSOR_MASK,
};
use std::alloc::{alloc, dealloc, Layout};
use std::ptr;

/// Size of a single arena chunk in bytes (64 KiB).
const CHUNK_SIZE: usize = 64 * 1024;
/// Alignment used for every arena allocation. **Must stay in lock-
/// step with `axle_common::abi::symbol::ARENA_ALIGN`** — codegen
/// emits the mask `~(ARENA_ALIGN - 1)` directly in the inlined
/// fast-path, so a divergence would corrupt every allocation.
/// The pairing is checked at unit-test time (see `tests::abi_align_matches`)
/// rather than via a const-assert because `axle_runtime` only has
/// `axle_common` as a build-dependency — we do not want to pull it
/// in as a runtime dependency just to evaluate one constant.
const ALIGN: usize = 16;

/// Maximum number of chunks the per-thread freelist retains across
/// `axle_arena_reset` calls. A pathological `arena Foo(); reset(); …`
/// loop would otherwise grow the freelist indefinitely (1000 cycles
/// → 64 MB per thread). Beyond the cap we drop the chunk's backing
/// alloc rather than pool it. 8 × 64 KiB = 512 KiB resident upper
/// bound per thread, plenty for the realistic arena-heavy workloads.
const MAX_FREELIST_CHUNKS: usize = 8;

// ── Chunk ────────────────────────────────────────────────────────────────────

struct ArenaChunk {
    /// Pointer to the start of the backing allocation.
    ptr: *mut u8,
    /// Allocation layout so we can free correctly.
    layout: Layout,
    /// Bump cursor used by the **legacy** [`axle_arena_allocate`]
    /// entry point. The inlined-fast-path callers do not touch
    /// this field — they track their own cursor in the codegen-
    /// emitted `@axle_arena_cursor` LLVM thread-local global.
    /// Storing one per chunk lets the legacy path reuse a chunk
    /// across many small allocations instead of burning one
    /// chunk per call (which would alias every returned pointer
    /// at offset zero).
    legacy_cursor: usize,
}

// Validated at compile time: CHUNK_SIZE and ALIGN are both non-zero
// powers of two, so the chunk layout is statically valid — editing
// either to an invalid value fails the build instead of panicking at
// runtime. Both are local constants (the runtime takes only
// `axle_common` as a build-dependency, not a runtime one); ALIGN is
// kept in lock-step with `axle_common::abi::symbol::ARENA_ALIGN` by
// `tests::abi_align_matches`.
const CHUNK_LAYOUT: Layout = match Layout::from_size_align(CHUNK_SIZE, ALIGN) {
    Ok(l) => l,
    Err(_) => panic!("arena chunk layout is statically invalid"),
};

impl ArenaChunk {
    /// Allocate a fresh 64 KiB chunk. Returns `None` on OOM.
    ///
    /// Leaf by construction: it never raises an exception, so it cannot
    /// re-enter the FFI surface while a `&mut ArenaState` borrow is held.
    /// The `IllegalStateException` for OOM is raised by the FFI entry
    /// point *after* the `with_state` closure returns (see
    /// [`axle_arena_alloc_slow`] / [`axle_arena_allocate`]), mirroring the
    /// `big_alloc` structure.
    fn new() -> Option<Self> {
        let layout = CHUNK_LAYOUT;
        // SAFETY: layout is non-zero and well-aligned (const-checked above).
        let ptr = unsafe { alloc(layout) };
        if ptr.is_null() {
            return None;
        }
        Some(Self {
            ptr,
            layout,
            legacy_cursor: 0,
        })
    }

    /// Bump-allocate `size` bytes from this chunk using the
    /// legacy per-chunk cursor. Returns `None` if the chunk does
    /// not have room.
    fn legacy_try_alloc(&mut self, size: usize) -> Option<*mut u8> {
        let aligned = align_up(self.legacy_cursor, ALIGN);
        // Use checked arithmetic so a wrap (theoretically possible on
        // 32-bit targets if the caller smuggles a `size` close to
        // `usize::MAX`) cannot silently return a pointer into an
        // overflow-sized slot. `axle_arena_allocate` bypasses the chunk
        // path when `size > CHUNK_SIZE` so the practical guard is
        // belt-and-braces against future regressions.
        let end = aligned.checked_add(size)?;
        if end > CHUNK_SIZE {
            return None;
        }
        // SAFETY: `aligned + size <= CHUNK_SIZE`, so the pointer
        // stays inside the chunk's allocation.
        let slot = unsafe { self.ptr.add(aligned) };
        self.legacy_cursor = end;
        Some(slot)
    }

    /// Reset the legacy cursor so the chunk can be reused.
    fn reset_legacy_cursor(&mut self) {
        self.legacy_cursor = 0;
    }
}

impl Drop for ArenaChunk {
    fn drop(&mut self) {
        // SAFETY: `ptr` + `layout` are the exact pair from `alloc` in `new()`.
        unsafe { dealloc(self.ptr, self.layout) }
    }
}

// ── State ─────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct ArenaState {
    /// Chunks currently in use (active chunk last).
    chunks: Vec<ArenaChunk>,
    /// Chunks that were reset and are ready for reuse.
    freelist: Vec<ArenaChunk>,
    /// "Big" allocations (size > CHUNK_SIZE) tracked for arena_reset.
    big_allocs: Vec<(*mut u8, Layout)>,
    /// Objects in this arena whose teardown has to run before their bytes are
    /// recycled, oldest first — see [`axle_arena_push_finalizer`].
    ///
    /// Empty for the case the arena exists for. A bump allocator's whole claim
    /// is that reclaiming costs O(chunks) and not O(objects), so this list must
    /// never be the price of allocating: it is pushed **only** for a class
    /// whose destructor does something, and a program of plain data leaves it
    /// at zero length and pays one comparison at the rewind.
    finalizers: Vec<(*mut u8, ArenaFinalizer)>,
}

/// A destructor the arena will invoke on one object before recycling its
/// storage: `extern "C" fn(*mut u8)`, the same shape every other
/// codegen→runtime function-pointer crossing uses (the resume fn, the spawn
/// thunk, [`crate::coro::types::ResultDrop`]'s class destructors).
pub type ArenaFinalizer = extern "C" fn(*mut u8);

impl ArenaState {
    /// The state a thread starts from: no chunks, nothing to reclaim.
    /// Four empty vectors, so a thread that never allocates in the arena
    /// pays one `Box` for the slot and no heap beyond it.
    const fn empty() -> Self {
        Self {
            chunks: Vec::new(),
            freelist: Vec::new(),
            big_allocs: Vec::new(),
            finalizers: Vec::new(),
        }
    }
}

thread_local! {
    /// Per-thread arena bookkeeping.
    ///
    /// In a [`LazySlot`](crate::lazy_slot::LazySlot), and not held
    /// directly: the state owns its chunk vectors, so it has a destructor,
    /// and a thread-local that must be dropped costs every binary its
    /// floor (see [`crate::lazy_slot`]). [`teardown`] gives the chunks
    /// back at the end of the thread body.
    ///
    /// The slot hands out a `&mut` with no borrow flag, which is what the
    /// old `UnsafeCell` bought: TLS is single-mutator, so a runtime borrow
    /// check would be dead weight on every alloc.
    static ARENA: crate::lazy_slot::LazySlot<ArenaState> =
        const { crate::lazy_slot::LazySlot::new() };
}

#[cfg(debug_assertions)]
thread_local! {
    /// Dev-only reentrance counter. Bumped before invoking the
    /// `with_state` closure, decremented after. Surfaces an aliased
    /// `&mut ArenaState` immediately instead of relying on the doc
    /// comment alone (UB is undebuggable; an assert is loud).
    static ARENA_BORROW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Get a long-lived mutable reference to this thread's arena state.
///
/// # Safety
///
/// Only sound while no other reference to the state is held on the
/// same thread. Inside this module every caller is a top-level
/// `extern "C"` entry point with no re-entrancy.
///
/// **INVARIANT — must not be called transitively from inside another
/// `with_state` closure.** Doing so would alias `&mut ArenaState`
/// and trigger immediate UB. Every closure body in this file is
/// strictly leaf-only: it only reads / writes the state fields and
/// calls helpers (`ArenaChunk::new`, `align_up`, `libc::dealloc`,
/// `Vec::push`/`pop`) that cannot re-enter the FFI surface. In
/// particular `ArenaChunk::new` never raises — an OOM is reported as
/// [`ArenaAlloc::Oom`] and the exception is raised by the entry point
/// after the borrow is released. Debug builds enforce the invariant via
/// [`ArenaBorrowGuard`].
#[inline(always)]
unsafe fn with_state<R>(f: impl FnOnce(&mut ArenaState) -> R) -> R {
    #[cfg(debug_assertions)]
    let _guard = ArenaBorrowGuard::new();
    // The slot's own no-reentrancy invariant is the one this fn doc
    // states, and the debug guard above is what asserts it.
    ARENA.with(|slot| slot.with(ArenaState::empty, f))
}

/// Release every chunk this thread's arena still holds.
///
/// Called by [`crate::thread_teardown::run`] — the explicit stand-in for
/// the destructor the thread-local deliberately does not have. A thread
/// that never allocated in the arena has nothing to give back.
pub(crate) fn teardown() {
    ARENA.with(|slot| slot.clear());
}

/// RAII bump for `ARENA_BORROW`. Increments on construction, asserts
/// the previous value was 0 (no reentrance), decrements on drop.
/// Only compiled in debug builds.
#[cfg(debug_assertions)]
struct ArenaBorrowGuard;

#[cfg(debug_assertions)]
impl ArenaBorrowGuard {
    fn new() -> Self {
        ARENA_BORROW.with(|c| {
            assert_eq!(
                c.get(),
                0,
                "arena re-entrance detected: with_state called transitively \
                 from another with_state closure — would alias &mut ArenaState"
            );
            c.set(1);
        });
        Self
    }
}

#[cfg(debug_assertions)]
impl Drop for ArenaBorrowGuard {
    fn drop(&mut self) {
        ARENA_BORROW.with(|c| c.set(0));
    }
}

#[inline]
fn align_up(offset: usize, align: usize) -> usize {
    // Plain `+`, not `saturating_add`: every call site keeps `offset`
    // bounded by `CHUNK_SIZE` (65536) before it reaches here —
    // `legacy_try_alloc` only stores a post-check `end <= CHUNK_SIZE`
    // into `legacy_cursor`, and `axle_arena_reset_to_mark` rejects any
    // mark whose cursor field exceeds `CHUNK_SIZE` before writing it
    // back into `legacy_cursor`. `offset + (align - 1)` therefore stays
    // orders of magnitude below `usize::MAX` on every target width.
    (offset + (align - 1)) & !(align - 1)
}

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
                crate::marshal::raise(
                    axle_common::lang::exception_name::ILLEGAL_STATE,
                    "arena: out of memory allocating chunk",
                );
                ptr::null_mut()
            }
        }
    }
}

fn big_alloc(size: usize) -> *mut u8 {
    let Ok(layout) = Layout::from_size_align(size, ALIGN) else {
        crate::marshal::raise(
            axle_common::lang::exception_name::ILLEGAL_STATE,
            "arena: invalid big-alloc layout",
        );
        return ptr::null_mut();
    };
    // SAFETY: layout is non-zero.
    let ptr = unsafe { alloc(layout) };
    if ptr.is_null() {
        crate::marshal::raise(
            axle_common::lang::exception_name::ILLEGAL_STATE,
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

/// Write the live chunk / big-allocation counts back to the codegen-emitted
/// `@axle_arena_chunks_len` / `@axle_arena_bigs_len` thread-local globals so the
/// inlined `mark` (which packs them) and `reset_to_mark` (which compares them)
/// stay in lock-step with the Rust chunk table. Null pointers are skipped —
/// Rust-side callers that don't drive the inlined fast path (tests, fuzz) pass
/// null and read the counts off the state directly.
///
/// # Safety
/// Each non-null pointer must be a valid, aligned, writable `i64`.
unsafe fn write_back_counts(state: &ArenaState, out_chunks_len: *mut i64, out_bigs_len: *mut i64) {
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

// ── Public FFI ────────────────────────────────────────────────────────────────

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
            // No active chunk or the active one is full: recycle from
            // freelist (or allocate fresh), serve the request directly
            // off the fresh chunk, then move it onto the active stack.
            // Doing the allocation before the push avoids the previous
            // `.last_mut().expect(…)` round-trip — that expect was
            // unreachable but fragile to maintain.
            let mut fresh = match state.freelist.pop() {
                Some(c) => c,
                None => match ArenaChunk::new() {
                    Some(c) => c,
                    None => return ArenaAlloc::Oom,
                },
            };
            fresh.reset_legacy_cursor();
            // A fresh CHUNK_SIZE-byte chunk always serves any
            // ≤CHUNK_SIZE request (`size > CHUNK_SIZE` was routed to
            // `big_alloc` above). A `None` here is an internal
            // invariant violation, not user-reachable — a null served
            // pointer, carrying no OOM raise.
            let Some(p) = fresh.legacy_try_alloc(size) else {
                return ArenaAlloc::Served(ptr::null_mut());
            };
            state.chunks.push(fresh);
            ArenaAlloc::Served(p)
        })
    };
    outcome.finish()
}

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
            // Reset every chunk's legacy cursor before recycling so
            // the next `axle_arena_allocate` call starts at offset 0.
            // Pool up to MAX_FREELIST_CHUNKS chunks; drop the rest so
            // a pathological alloc/reset loop can't pin unbounded
            // memory in the freelist. `ArenaChunk::drop` deallocates
            // the backing buffer when the pop falls off the end.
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
        // Atomically clear the inlined-fast-path globals so the next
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

/// Snapshot the current arena state into a single opaque `u64`
/// "mark" that [`axle_arena_reset_to_mark`] uses to rewind the
/// allocator back to this point.
///
/// The encoding packs three counters :
///
///   bits 48..64 — `chunks.len()` (in-use chunk count)
///   bits 32..48 — `big_allocs.len()`
///   bits  0..32 — the bump cursor within the active chunk
///
/// The packing trades off "very small per-mark cost" (one u64 load + one u64 store, both ABI-friendly) against the small risk of overflow on a thread that has minted more than 65 535 chunks or big allocations without a reset. Either count is realistic only in pathological code ; debug builds will hit the cap loudly via the `debug_assert!` below.
///
/// `cursor` is the caller's live bump position — the value of the
/// codegen-emitted `@axle_arena_cursor` thread-local global, loaded
/// at the mark site. The runtime cannot read that global itself, and
/// the per-chunk `legacy_cursor` tracks only the [`axle_arena_allocate`]
/// path, which the inlined fast path never advances. Reading
/// `legacy_cursor` here would hand `reset_to_mark` a stale offset and
/// rewind the bump pointer over the enclosing scope's live objects.
#[no_mangle]
pub extern "C" fn axle_arena_mark(cursor: i64) -> u64 {
    // SAFETY: top-level entry, no reentrancy.
    unsafe {
        with_state(|state| {
            debug_assert!(
                state.chunks.len() <= u16::MAX as usize,
                "axle_arena_mark: chunks.len() {} exceeds u16 capacity",
                state.chunks.len()
            );
            debug_assert!(
                state.big_allocs.len() <= u16::MAX as usize,
                "axle_arena_mark: big_allocs.len() {} exceeds u16 capacity",
                state.big_allocs.len()
            );
            // Saturate the two counts to the 16-bit field width in every
            // build, not just via the `debug_assert` above (compiled out
            // in release): a `chunks.len() > u16::MAX` would otherwise
            // shift bits past the u64 and corrupt the packed mark. A
            // saturated count over-counts, which `reset_to_mark` clamps to
            // the live lengths — so the mark stays a safe no-op rather than
            // a fabricated out-of-table state.
            let chunks_len = (state.chunks.len() as u64).min(ARENA_MARK_COUNT_MASK);
            let bigs_len = (state.big_allocs.len() as u64).min(ARENA_MARK_COUNT_MASK);
            (chunks_len << ARENA_MARK_CHUNKS_SHIFT)
                | (bigs_len << ARENA_MARK_BIGS_SHIFT)
                | ((cursor as u64) & ARENA_MARK_CURSOR_MASK)
        })
    }
}

/// Register `dtor` to run on `ptr` before the arena recycles the chunk it
/// lives in.
///
/// # Why an arena has a finalizer list at all
///
/// A rewind is a bulk free: chunks go back to the freelist as raw bytes, and
/// the runtime has no record of what lived in them. That is the arena's whole
/// performance claim, and it is why a class whose teardown *does* something
/// could not be arena-resident — the reset would skip it.
///
/// The claim survives because this list is not a record of what lived in the
/// chunks. It is a record of the objects that asked, and only a class whose
/// [`Finalization`](axle_hir::Finalization) is not `Trivial` asks. A program of
/// plain data pushes nothing and the rewind stays O(chunks); a program with ten
/// resource-owning objects pays for ten.
///
/// # Ordering
///
/// LIFO at the rewind, matching every other teardown order the language holds:
/// `defer` flushes last-registered-first, and a class releases its fields in
/// reverse declaration order. An object constructed after another may hold a
/// reference to it, so the later one has to be torn down first.
#[no_mangle]
pub extern "C" fn axle_arena_push_finalizer(ptr: *mut u8, dtor: ArenaFinalizer) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: top-level entry, no reentrancy — the push touches only the Vec.
    unsafe { with_state(|state| state.finalizers.push((ptr, dtor))) }
}

/// How many finalizers this thread's arena currently holds.
///
/// The watermark an arena frame captures at its mark and hands back to
/// [`axle_arena_reset_to_mark`], so the rewind runs exactly the finalizers
/// registered inside that frame and none of its caller's. Read by codegen's
/// inlined mark, which cannot reach the thread-local table itself.
#[no_mangle]
pub extern "C" fn axle_arena_finalizers_len() -> i64 {
    // SAFETY: top-level entry, no reentrancy.
    unsafe { with_state(|state| state.finalizers.len() as i64) }
}

/// Run every finalizer registered after `watermark`, most recent first.
///
/// # Why this is its own entry point and not part of the rewind
///
/// The rewind's `mark` is a saturated `u64` — 16 bits of chunk count, 16 of big
/// count, 32 of cursor — with no room for a fourth field, and widening its
/// signature would make every arena frame in the program pay for a list almost
/// none of them use. Instead the emission is **gated**: codegen emits this call
/// only in a scope that actually allocated a finalizing object, so a program of
/// plain data does not pay a comparison, let alone a call.
///
/// # Ordering, and why before the rewind
///
/// Called **before** the rewind, because the objects live in the chunks the
/// rewind is about to recycle: running them afterwards would hand each
/// destructor storage already back on the freelist.
///
/// The list is drained into a local vector before any destructor runs, and the
/// run happens **outside** the state borrow. A destructor is user code and may
/// allocate — a `drop()` that formats a message bumps this very arena — so
/// holding the single-mutator TLS borrow across the call is exactly the
/// reentrancy the debug guard exists to catch. Draining first also makes the
/// walk idempotent: an entry that has run is gone, so a second call with the
/// same watermark (an unwind edge crossing a normal exit) runs nothing twice.
///
/// # Safety
///
/// `watermark` must come from an [`axle_arena_finalizers_len`] call on this
/// thread, taken at the mark this rewind pairs with. A larger value runs
/// nothing; a smaller one runs a caller's finalizers early, on objects it still
/// holds.
#[no_mangle]
pub extern "C" fn axle_arena_run_finalizers_to(watermark: i64) {
    run_finalizers_above(watermark.max(0) as usize);
}

/// See [`axle_arena_run_finalizers_to`].
fn run_finalizers_above(watermark: usize) {
    // SAFETY: top-level entry, no reentrancy — the split touches only the Vec.
    let pending = unsafe {
        with_state(|state| {
            let at = watermark.min(state.finalizers.len());
            state.finalizers.split_off(at)
        })
    };
    for (ptr, dtor) in pending.into_iter().rev() {
        // `dtor` is a safe `extern "C" fn` value resolved by codegen for the
        // class of the object at `ptr`; calling it needs no `unsafe` of its
        // own, and `ptr` was non-null when registered and lives in a chunk this
        // rewind has not yet popped.
        dtor(ptr);
    }
}

/// Rewind the arena back to a snapshot taken by [`axle_arena_mark`].
/// Releases every chunk and big allocation pushed since the mark ;
/// the bump cursor is restored to the marked value so allocations
/// made between the mark and the rewind are reclaimed in
/// O(chunks-since-mark) without touching the system allocator.
/// Everything allocated *before* the mark stays live — that is the
/// nesting contract an arena frame relies on when it returns to its
/// caller.
///
/// Codegen passes the addresses of the five thread-local fast-path
/// globals so the inlined bump-pointer site keeps tracking the active
/// chunk. `*out_cursor` receives the cursor the mark captured, which
/// is the caller's own `@axle_arena_cursor` value at the mark site —
/// the runtime cannot read that global itself. `*out_chunks_len` /
/// `*out_bigs_len` receive the post-rewind counts so the inlined mark
/// that follows packs the corrected table lengths.
///
/// This is the cold path: codegen inlines the common rewind (counts
/// unchanged since the mark → a bare `@axle_arena_cursor` store) and
/// only calls here when a chunk swap or big allocation happened since
/// the mark, so the excess must be popped and freed.
///
/// # Safety
///
/// Each non-null output pointer must be a valid, aligned pointer to
/// its respective type. `mark` must have been produced by an
/// earlier [`axle_arena_mark`] call on the same thread — passing a
/// foreign or stale value is undefined behaviour (the encoding does
/// not carry a thread identifier or counter).
#[no_mangle]
pub unsafe extern "C" fn axle_arena_reset_to_mark(
    mark: u64,
    out_cursor: *mut i64,
    out_base: *mut *mut u8,
    out_end: *mut i64,
    out_chunks_len: *mut i64,
    out_bigs_len: *mut i64,
) {
    // A `target_cursor` past the active chunk's capacity is a corrupt or
    // foreign mark: writing it into `legacy_cursor` (and the inlined
    // fast-path cursor below) would let the next bump-pointer allocation
    // hand out a pointer beyond the chunk and overrun the heap. The cursor
    // is a byte offset into a `CHUNK_SIZE` chunk, so a value above
    // `CHUNK_SIZE` cannot be valid — reject the whole reset rather than
    // restore an out-of-range state.
    if (mark & ARENA_MARK_CURSOR_MASK) as usize > CHUNK_SIZE {
        return;
    }
    // SAFETY: top-level entry, no reentrancy.
    unsafe {
        // One `with_state` take of the TLS: pop past the mark, restore the
        // cursor, then read back the surviving active chunk's base — all the
        // reads the output writes below need — so the fast-path globals are
        // derived from a single coherent snapshot instead of three separate
        // borrows.
        let base = with_state(|state| {
            // Clamp the counters to the live table lengths before any pop:
            // a corrupt mark could encode more chunks / big allocations
            // than currently exist, and the pop loops below are guarded by
            // `len() > target`, so an over-large target would silently skip
            // the rewind. Clamping keeps the targets within the table so a
            // bogus mark rewinds to (at most) the current top instead of
            // restoring a fabricated count.
            let target_chunks =
                ((mark >> ARENA_MARK_CHUNKS_SHIFT) as usize).min(state.chunks.len());
            let target_bigs = (((mark >> ARENA_MARK_BIGS_SHIFT) & ARENA_MARK_COUNT_MASK) as usize)
                .min(state.big_allocs.len());
            let target_cursor = (mark & ARENA_MARK_CURSOR_MASK) as usize;

            // Pop chunks pushed past the mark. Recycle into the
            // freelist (subject to the freelist cap) or drop on the
            // floor — `ArenaChunk::drop` deallocates the backing
            // buffer either way.
            while state.chunks.len() > target_chunks {
                let mut chunk = state.chunks.pop().expect("loop guard guarantees a chunk");
                if state.freelist.len() < MAX_FREELIST_CHUNKS {
                    chunk.reset_legacy_cursor();
                    state.freelist.push(chunk);
                }
            }
            // Release big allocations pushed past the mark.
            while state.big_allocs.len() > target_bigs {
                let (ptr, layout) = state
                    .big_allocs
                    .pop()
                    .expect("loop guard guarantees an entry");
                // SAFETY: ptr / layout were produced by `alloc` in
                // `big_alloc`.
                dealloc(ptr, layout);
            }
            // Restore the legacy cursor on the surviving active
            // chunk so the `axle_arena_allocate` path resumes from
            // the marked offset.
            if let Some(chunk) = state.chunks.last_mut() {
                chunk.legacy_cursor = target_cursor;
            }
            // Refresh the count globals with the rewound table lengths so
            // the next inlined mark packs the corrected counts.
            // SAFETY: out-pointers per fn contract; `state` is the live borrow.
            write_back_counts(state, out_chunks_len, out_bigs_len);
            // Active chunk base after the rewind. Null when no chunks
            // remain (mark was taken before any allocation).
            state
                .chunks
                .last()
                .map(|c| c.ptr)
                .unwrap_or(ptr::null_mut())
        });

        // Update the inlined-fast-path globals so the next
        // allocation through the bump pointer reflects the rewound
        // state. The cursor and chunk_end are derived from the
        // active chunk ; codegen passes the captured base/end for
        // efficiency (the runtime would otherwise need to recompute
        // them).
        if !out_cursor.is_null() {
            *out_cursor = (mark & ARENA_MARK_CURSOR_MASK) as i64;
        }
        if !out_base.is_null() {
            *out_base = base;
        }
        if !out_end.is_null() {
            // `@axle_arena_chunk_end` is a byte **offset** cap, not an
            // address: the inlined fast path compares the offset cursor
            // (`new_cur`) against it and forms the pointer as
            // `base + offset`. It must therefore be `CHUNK_SIZE` — exactly
            // what `axle_arena_alloc_slow` writes — whenever a chunk
            // survives the rewind, and `0` when none does (no active chunk,
            // so the next allocation slow-paths). A non-null `base` is
            // exactly "a chunk survived", so it is the same discriminator.
            // Writing the *address* `chunk.ptr + size` here (an earlier
            // mismatch) left the fast-path `fits` check comparing an offset
            // against a pointer.
            *out_end = if base.is_null() { 0 } else { CHUNK_SIZE as i64 };
        }
    }
}

/// Tear down the thread-local arena entirely: deallocate every
/// in-use chunk, every freelist chunk, and every outstanding big
/// allocation. Intended for end-of-thread / end-of-program teardown
/// when chunk reuse is no longer valuable.
///
/// **Does NOT zero the inlined fast-path TLS globals**
/// (`@axle_arena_cursor` / `@axle_arena_chunk_base` /
/// `@axle_arena_chunk_end`). Those live on the LLVM side
/// (`set_thread_local(true)`) and are not reachable from Rust. The
/// only current caller is [`crate::exception::axle_unhandled_exception`],
/// which terminates the process immediately after — the stale TLS
/// values never get read. If a future caller wants to keep running
/// after free-all, codegen must emit a paired
/// `axle_arena_reset(&cursor, &base, &end)` at the same site so the
/// fast path doesn't dereference a freed chunk on its next
/// allocation.
#[no_mangle]
pub extern "C" fn axle_arena_free_all() {
    // Every registered teardown runs first, and for the same reason a rewind
    // runs its own: the objects live in the chunks about to be released. This
    // is thread shutdown, so the watermark is zero — nothing outlives it.
    run_finalizers_above(0);
    // SAFETY: top-level entry, no reentrancy.
    unsafe {
        with_state(|state| {
            for (ptr, layout) in state.big_allocs.drain(..) {
                // SAFETY: pair produced by `alloc` in `big_alloc`.
                dealloc(ptr, layout);
            }
            state.chunks.clear();
            state.freelist.clear();
        });
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// The three thread-local globals codegen emits, as plain locals.
    /// Threading them through [`InlineBump::alloc`] mirrors what the
    /// inlined fast path does in LLVM IR, so these tests exercise the
    /// cursor the compiler actually advances rather than the per-chunk
    /// `legacy_cursor` that only [`axle_arena_allocate`] touches.
    struct InlineBump {
        cursor: i64,
        base: *mut u8,
        end: i64,
        chunks_len: i64,
        bigs_len: i64,
    }

    impl InlineBump {
        fn new() -> Self {
            Self {
                cursor: 0,
                base: ptr::null_mut(),
                end: 0,
                chunks_len: 0,
                bigs_len: 0,
            }
        }

        /// Transcription of `arena_inline::emit_arena_alloc`: align the
        /// cursor, take the fast path when the bump fits in the active
        /// chunk, otherwise fall through to the slow path — which now also
        /// writes back the chunk / big counts.
        fn alloc(&mut self, size: usize) -> *mut u8 {
            let aligned = align_up(self.cursor as usize, ALIGN) as i64;
            let new_cur = aligned + size as i64;
            if new_cur <= self.end {
                self.cursor = new_cur;
                // SAFETY: the `new_cur <= end` check is the fast path's
                // own bound — `base + aligned` stays inside the chunk.
                return unsafe { self.base.add(aligned as usize) };
            }
            // SAFETY: the five out-pointers address live, aligned locals.
            unsafe {
                axle_arena_alloc_slow(
                    size as u64,
                    &mut self.cursor,
                    &mut self.base,
                    &mut self.end,
                    &mut self.chunks_len,
                    &mut self.bigs_len,
                )
            }
        }

        /// Transcription of `emit_arena_mark`: pack the live count globals
        /// and cursor inline — the same bit layout the runtime unpacks — with
        /// no `axle_arena_mark` FFI call.
        fn mark(&self) -> u64 {
            ((self.chunks_len as u64) << 48)
                | ((self.bigs_len as u64) << 32)
                | ((self.cursor as u64) & 0xFFFF_FFFF)
        }

        /// Transcription of `emit_arena_reset_to_mark`: when no chunk / big
        /// was pushed since the mark the rewind is a bare cursor store; only
        /// a count mismatch drops to the runtime pop+free cold path.
        fn rewind(&mut self, mark: u64) {
            let marked_chunks = (mark >> 48) as i64;
            let marked_bigs = ((mark >> 32) & 0xFFFF) as i64;
            let marked_cursor = (mark & 0xFFFF_FFFF) as i64;
            if self.chunks_len == marked_chunks && self.bigs_len == marked_bigs {
                self.cursor = marked_cursor;
                return;
            }
            // SAFETY: the five out-pointers address live, aligned locals.
            unsafe {
                axle_arena_reset_to_mark(
                    mark,
                    &mut self.cursor,
                    &mut self.base,
                    &mut self.end,
                    &mut self.chunks_len,
                    &mut self.bigs_len,
                )
            };
        }
    }

    #[test]
    fn slow_path_returns_aligned_ptr_and_writes_outputs() {
        std::thread::spawn(|| {
            let mut cursor: i64 = 0;
            let mut base: *mut u8 = ptr::null_mut();
            let mut end: i64 = 0;

            let p = unsafe {
                axle_arena_alloc_slow(
                    64,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert!(!p.is_null());
            assert_eq!(p as usize % ALIGN, 0);
            assert!(!base.is_null());
            assert_eq!(end, CHUNK_SIZE as i64);
            assert!(cursor >= 64);

            unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn slow_path_big_alloc_leaves_chunk_state_untouched() {
        std::thread::spawn(|| {
            let mut cursor: i64 = 42;
            let mut base: *mut u8 = 0xDEAD_BEEF as *mut u8;
            let mut end: i64 = 1234;

            let p = unsafe {
                axle_arena_alloc_slow(
                    (CHUNK_SIZE + 1) as u64,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert!(!p.is_null());
            // Big alloc leaves the active-chunk state intact.
            assert_eq!(cursor, 42);
            assert_eq!(base, 0xDEAD_BEEF as *mut u8);
            assert_eq!(end, 1234);

            unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn legacy_allocate_and_reset_basic() {
        std::thread::spawn(|| {
            let p1 = axle_arena_allocate(64);
            assert!(!p1.is_null());
            unsafe { p1.write_bytes(0xAB, 64) };
            unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            let p2 = axle_arena_allocate(64);
            assert!(!p2.is_null());
            unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn zero_size_returns_null_legacy() {
        std::thread::spawn(|| {
            assert!(axle_arena_allocate(0).is_null());
            let mut c: i64 = 0;
            let mut b: *mut u8 = ptr::null_mut();
            let mut e: i64 = 0;
            assert!(unsafe {
                axle_arena_alloc_slow(0, &mut c, &mut b, &mut e, ptr::null_mut(), ptr::null_mut())
            }
            .is_null());
        })
        .join()
        .unwrap();
    }

    /// After a reset the slow path must hand back a freshly
    /// recycled chunk on the next allocation. We simulate the codegen-side global-zeroing by
    /// passing the addresses of three stack-locals to
    /// `axle_arena_reset` and verify they come back as 0 / null / 0.
    #[test]
    fn reset_clears_globals_then_recycles_chunk() {
        std::thread::spawn(|| {
            let mut cursor: i64 = 0;
            let mut base: *mut u8 = ptr::null_mut();
            let mut end: i64 = 0;

            let p1 = unsafe {
                axle_arena_alloc_slow(
                    64,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert!(!p1.is_null());
            let base_before = base;

            unsafe { axle_arena_reset(&mut cursor, &mut base, &mut end) };
            assert_eq!(cursor, 0);
            assert!(base.is_null());
            assert_eq!(end, 0);

            let p2 = unsafe {
                axle_arena_alloc_slow(
                    64,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert!(!p2.is_null());
            // The chunk pool recycled the freelist entry — same backing
            // memory as before.
            assert_eq!(base, base_before);
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// Pin the runtime's `ALIGN` to the ABI symbol so the inlined
    /// fast-path mask emitted by codegen never diverges from the
    /// alignment the runtime enforces.
    #[test]
    fn abi_align_matches() {
        assert_eq!(ALIGN as u64, axle_common::abi::symbol::ARENA_ALIGN);
    }

    #[test]
    fn test_mark_at_start_reset_to_start_is_a_noop() {
        std::thread::spawn(|| {
            let m = axle_arena_mark(0);
            assert_eq!(m, 0, "fresh thread mark must be zero");
            let mut cursor: i64 = 99;
            let mut base: *mut u8 = ptr::null_mut();
            let mut end: i64 = 1234;
            unsafe {
                axle_arena_reset_to_mark(
                    m,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert_eq!(cursor, 0);
            assert!(base.is_null());
            assert_eq!(end, 0);
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// The mark must carry the *inlined* bump cursor, not the per-chunk
    /// `legacy_cursor`. Driving the allocator through [`InlineBump`]
    /// leaves `legacy_cursor` at zero, so a mark that read it would
    /// rewind to offset 0 and hand the pre-mark allocation's storage
    /// back out — silently aliasing a live object.
    #[test]
    fn test_reset_to_mark_rewinds_inline_bump_cursor() {
        std::thread::spawn(|| {
            let mut arena = InlineBump::new();
            let p0 = arena.alloc(64);
            assert!(!p0.is_null());

            let m = arena.mark();
            let p1 = arena.alloc(128);
            assert!(!p1.is_null());
            assert_ne!(p1, p0, "post-mark alloc must not alias the pre-mark one");

            arena.rewind(m);

            let p2 = arena.alloc(128);
            assert_eq!(p2, p1, "rewound allocator must reuse the post-mark slot");
            assert_ne!(p2, p0, "rewind must not reclaim the pre-mark allocation");
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// The nesting contract: an inner scope's rewind reclaims only what
    /// the inner scope allocated. This is the invariant that lets an
    /// arena-using callee return without freeing the arena objects its
    /// caller still holds.
    #[test]
    fn test_reset_to_mark_nested_scopes_preserve_outer_allocation() {
        std::thread::spawn(|| {
            let mut arena = InlineBump::new();
            let outer_mark = arena.mark();

            let a = arena.alloc(64);
            assert!(!a.is_null());
            // SAFETY: `a` is a live 64-byte arena allocation.
            unsafe { ptr::write(a.cast::<u64>(), 0xA11CE) };

            let inner_mark = arena.mark();
            let b = arena.alloc(128);
            assert!(!b.is_null());
            assert_ne!(a, b);
            arena.rewind(inner_mark);

            // `a` predates the inner mark: its storage must be intact,
            // and the inner scope's bytes must not have been handed back
            // on top of it.
            // SAFETY: `a` is still live — the inner rewind stopped short.
            assert_eq!(unsafe { ptr::read(a.cast::<u64>()) }, 0xA11CE);
            let c = arena.alloc(128);
            assert_eq!(c, b, "inner scope's storage is reusable after rewind");
            // SAFETY: `a` is still live.
            assert_eq!(unsafe { ptr::read(a.cast::<u64>()) }, 0xA11CE);

            arena.rewind(outer_mark);
            let d = arena.alloc(64);
            assert_eq!(d, a, "outer rewind reclaims the outer allocation");
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// `@axle_arena_chunk_end` is a byte-**offset** cap (the fast path
    /// compares the offset cursor against it and forms the pointer as
    /// `base + offset`). After a rewind that keeps the active chunk it must
    /// therefore be `CHUNK_SIZE`, exactly as the slow path writes — never
    /// the chunk's end *address*. Writing the address left the fast-path
    /// `fits` check comparing an offset against a pointer, corrupting the
    /// next allocation across a nested rewind (arena_nested_call_no_uaf).
    #[test]
    fn test_reset_to_mark_writes_offset_end_not_address() {
        std::thread::spawn(|| {
            let mut arena = InlineBump::new();
            // A chunk must exist *before* the mark, so the rewind keeps it
            // (a mark taken at chunks=0 would pop the chunk on rewind).
            let _pre = arena.alloc(64);
            let m = arena.mark();
            let _a = arena.alloc(64);
            arena.rewind(m);
            assert_eq!(
                arena.end, CHUNK_SIZE as i64,
                "end is the offset cap CHUNK_SIZE, not the chunk end address"
            );
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// The three fast-path outputs must stay mutually coherent after the
    /// single-`with_state` rewind: the cursor is the marked offset, and a
    /// surviving active chunk yields a non-null base paired with the
    /// `CHUNK_SIZE` offset cap (both derived from the same snapshot).
    #[test]
    fn test_reset_to_mark_outputs_coherent_from_single_snapshot() {
        std::thread::spawn(|| {
            let mut arena = InlineBump::new();
            let _pre = arena.alloc(64);
            let m = arena.mark();
            let marked_cursor = arena.cursor;
            let _a = arena.alloc(256);
            arena.rewind(m);
            assert_eq!(arena.cursor, marked_cursor, "cursor rewinds to the mark");
            assert!(!arena.base.is_null(), "surviving chunk yields a base");
            assert_eq!(
                arena.end, CHUNK_SIZE as i64,
                "end is the offset cap paired with the non-null base",
            );
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn test_reset_to_mark_releases_post_mark_big_allocs() {
        std::thread::spawn(|| {
            let mut arena = InlineBump::new();
            let m = arena.mark();
            let big = arena.alloc(CHUNK_SIZE + 1);
            assert!(!big.is_null());
            // The big-alloc was tracked ; the mark predates it, so a
            // rewind must release it (the registry shrinks back to
            // the marked length).
            arena.rewind(m);
            // Re-allocate; the freed big-alloc slot may or may not be
            // returned, but the allocator must not crash.
            let p = arena.alloc(64);
            assert!(!p.is_null());
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn test_reset_to_mark_rejects_out_of_range_cursor() {
        std::thread::spawn(|| {
            // Allocate so a real active chunk exists, then forge a mark
            // whose cursor field exceeds CHUNK_SIZE — a corrupt/foreign
            // value the encoding cannot legitimately produce.
            let p0 = axle_arena_allocate(64);
            assert!(!p0.is_null());
            let bogus_cursor = (CHUNK_SIZE as u64) + 1;
            // chunks=1, bigs=0, cursor=out-of-range.
            let forged = (1u64 << 48) | bogus_cursor;
            let mut cursor: i64 = 7;
            let mut base: *mut u8 = ptr::null_mut();
            let mut end: i64 = 7;
            unsafe {
                axle_arena_reset_to_mark(
                    forged,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            // The reset is rejected: the output cursor is left untouched
            // (no out-of-range value written) and the next allocation
            // still succeeds against an uncorrupted bump pointer.
            assert_eq!(cursor, 7, "out-of-range cursor must not be written out");
            let p1 = axle_arena_allocate(64);
            assert!(!p1.is_null());
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn free_all_releases_chunks_and_big_allocs() {
        std::thread::spawn(|| {
            let small = axle_arena_allocate(64);
            assert!(!small.is_null());
            let big = axle_arena_allocate(CHUNK_SIZE + 1);
            assert!(!big.is_null());

            unsafe { axle_arena_reset(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            axle_arena_free_all();

            let after = axle_arena_allocate(64);
            assert!(!after.is_null());
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    // ── Inlined mark / reset ↔ runtime contract ───────────────────────
    // The mark and reset are emitted inline by codegen (no FFI call on the
    // hot path); they read/pack the `@axle_arena_chunks_len` /
    // `@axle_arena_bigs_len` count globals that `axle_arena_alloc_slow` and
    // `axle_arena_reset_to_mark` write back. These tests are the anti-drift
    // lock on that shared bit layout + writeback.

    /// SSOT: the bit layout codegen packs inline (`emit_arena_mark`,
    /// mirrored by `InlineBump::mark`) must be identical to what the runtime
    /// `axle_arena_mark` packs from the live table — otherwise the inlined
    /// mark and the runtime unpack in `reset_to_mark` would read different
    /// fields and rewind to a fabricated state.
    #[test]
    fn test_inline_mark_pack_equals_runtime_mark_pack() {
        std::thread::spawn(|| {
            let mut bump = InlineBump::new();
            // Two allocs so a chunk is pushed and the count globals are
            // non-zero (an all-zero mark would pass a layout mismatch).
            assert!(!bump.alloc(64).is_null());
            assert!(!bump.alloc(128).is_null());
            assert_eq!(bump.chunks_len, 1, "one chunk after two small allocs");

            let inline_mark = bump.mark();
            let runtime_mark = axle_arena_mark(bump.cursor);
            assert_eq!(
                inline_mark, runtime_mark,
                "inlined pack and runtime pack must agree bit-for-bit"
            );
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// `axle_arena_alloc_slow` must write the live `chunks.len()` back to
    /// `out_chunks_len` so the inlined mark that follows packs the real count.
    #[test]
    fn test_alloc_slow_writes_back_chunk_count() {
        std::thread::spawn(|| {
            let mut cursor: i64 = 0;
            let mut base: *mut u8 = ptr::null_mut();
            let mut end: i64 = 0;
            let mut chunks_len: i64 = -1;
            let mut bigs_len: i64 = -1;

            let p = unsafe {
                axle_arena_alloc_slow(
                    64,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    &mut chunks_len,
                    &mut bigs_len,
                )
            };
            assert!(!p.is_null());
            assert_eq!(chunks_len, 1, "first slow alloc pushes exactly one chunk");
            assert_eq!(bigs_len, 0, "no big allocation happened");
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// A `size > CHUNK_SIZE` request bumps `bigs_len` and leaves `chunks_len`
    /// untouched — the big-alloc path bypasses the chunk pool but must still
    /// refresh the count globals the inlined mark reads.
    #[test]
    fn test_alloc_slow_big_writes_bigs_len_not_chunks() {
        std::thread::spawn(|| {
            let mut cursor: i64 = 0;
            let mut base: *mut u8 = ptr::null_mut();
            let mut end: i64 = 0;
            let mut chunks_len: i64 = -1;
            let mut bigs_len: i64 = -1;

            let p = unsafe {
                axle_arena_alloc_slow(
                    (CHUNK_SIZE + 1) as u64,
                    &mut cursor,
                    &mut base,
                    &mut end,
                    &mut chunks_len,
                    &mut bigs_len,
                )
            };
            assert!(!p.is_null());
            assert_eq!(chunks_len, 0, "big alloc pushes no chunk");
            assert_eq!(bigs_len, 1, "big alloc pushes exactly one big allocation");
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// Inlined fast reset: when no chunk / big was pushed since the mark, the
    /// rewind is a bare cursor restore — the active chunk survives and is
    /// reused, and the count field is unchanged.
    #[test]
    fn test_inline_fast_reset_same_chunk_rewinds_cursor() {
        std::thread::spawn(|| {
            let mut bump = InlineBump::new();
            assert!(!bump.alloc(64).is_null());
            let mark = bump.mark();
            let base_at_mark = bump.base;
            let cursor_at_mark = bump.cursor;

            // Another same-chunk alloc: no swap, so counts stay equal and the
            // rewind takes the inlined fast path.
            assert!(!bump.alloc(128).is_null());
            assert!(bump.cursor > cursor_at_mark);
            assert_eq!(bump.chunks_len, 1, "still one chunk (no swap)");

            bump.rewind(mark);
            assert_eq!(
                bump.cursor, cursor_at_mark,
                "fast reset restores the cursor"
            );
            assert_eq!(bump.base, base_at_mark, "the active chunk was not freed");
            assert_eq!(bump.chunks_len, 1, "fast reset frees no chunk");
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// Inlined slow reset: a chunk swap since the mark makes the counts
    /// differ, so the rewind drops to the runtime cold path, which pops +
    /// frees the excess chunk and restores every global — including the
    /// counts, so a subsequent mark packs the rewound state.
    #[test]
    fn test_inline_slow_reset_frees_swapped_chunk_and_restores_counts() {
        std::thread::spawn(|| {
            let mut bump = InlineBump::new();
            // Fill a whole chunk so the next alloc must swap.
            assert!(!bump.alloc(CHUNK_SIZE).is_null());
            assert_eq!(bump.chunks_len, 1);
            let mark = bump.mark();
            let cursor_at_mark = bump.cursor;

            // This swaps to a second chunk (counts diverge from the mark).
            assert!(!bump.alloc(64).is_null());
            assert_eq!(bump.chunks_len, 2, "the fill-then-alloc swapped a chunk");

            bump.rewind(mark);
            assert_eq!(bump.chunks_len, 1, "slow reset popped the swapped chunk");
            assert_eq!(
                bump.cursor, cursor_at_mark,
                "slow reset restored the cursor"
            );

            // The restored counts must round-trip: a fresh mark packs
            // chunks_len == 1, matching the original mark's chunk field.
            let mark2 = bump.mark();
            assert_eq!(
                mark2 >> 48,
                1,
                "the mark after the rewind packs the restored chunk count"
            );
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    // ── Finalizers ────────────────────────────────────────────────────────

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    /// Order of the destructor calls this thread observed, as the low byte of
    /// each object pointer — enough to tell three registrations apart.
    static FINAL_ORDER: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    static FINAL_RUNS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn record(ptr: *mut u8) {
        FINAL_RUNS.fetch_add(1, Ordering::SeqCst);
        // SAFETY: the test registers pointers into a live boxed byte, and the
        // finalizer runs before any chunk is recycled.
        FINAL_ORDER.lock().unwrap().push(unsafe { *ptr });
    }

    fn reset_recording() {
        FINAL_RUNS.store(0, Ordering::SeqCst);
        FINAL_ORDER.lock().unwrap().clear();
    }

    /// Registered teardowns run **LIFO**, and only those above the watermark.
    ///
    /// The watermark is the whole nesting contract restated for finalizers: an
    /// inner frame must run what it registered and nothing its caller did, or a
    /// caller's object is torn down while the caller still holds it.
    #[test]
    fn test_finalizers_run_lifo_and_stop_at_the_watermark() {
        thread::spawn(|| {
            reset_recording();
            let mut outer = Box::new(1u8);
            let mut a = Box::new(2u8);
            let mut b = Box::new(3u8);

            // The caller's object, registered before the inner frame's mark.
            axle_arena_push_finalizer(outer.as_mut() as *mut u8, record);
            let watermark = axle_arena_finalizers_len();
            assert_eq!(watermark, 1, "the caller's registration is below the mark");

            axle_arena_push_finalizer(a.as_mut() as *mut u8, record);
            axle_arena_push_finalizer(b.as_mut() as *mut u8, record);

            axle_arena_run_finalizers_to(watermark);
            assert_eq!(
                *FINAL_ORDER.lock().unwrap(),
                vec![3u8, 2u8],
                "LIFO, and the caller's object is untouched — a later object may reference an earlier one, so it is torn down first"
            );

            // Idempotent: the entries are drained, so a second exit edge over
            // the same watermark runs nothing twice.
            axle_arena_run_finalizers_to(watermark);
            assert_eq!(FINAL_RUNS.load(Ordering::SeqCst), 2, "no entry ran twice");

            // Thread shutdown takes the rest.
            axle_arena_free_all();
            assert_eq!(
                *FINAL_ORDER.lock().unwrap(),
                vec![3u8, 2u8, 1u8],
                "free_all runs what the frames left, still LIFO"
            );
        })
        .join()
        .unwrap();
    }

    /// A destructor may allocate in the very arena being rewound.
    ///
    /// User code runs here — a `drop()` that formats a message bumps this
    /// arena — so the list is drained and the calls happen outside the
    /// single-mutator TLS borrow. Held across the call, the debug reentrance
    /// guard fires; in release it would be an aliased `&mut ArenaState`.
    #[test]
    fn test_a_finalizer_may_allocate_in_the_arena_it_is_rewinding() {
        static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn allocates(_ptr: *mut u8) {
            let p = axle_arena_allocate(32);
            assert!(!p.is_null(), "the arena served the destructor's request");
            ALLOCATED.fetch_add(1, Ordering::SeqCst);
        }
        thread::spawn(|| {
            ALLOCATED.store(0, Ordering::SeqCst);
            let mut obj = Box::new(7u8);
            axle_arena_push_finalizer(obj.as_mut() as *mut u8, allocates);
            axle_arena_run_finalizers_to(0);
            assert_eq!(ALLOCATED.load(Ordering::SeqCst), 1);
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }

    /// A null object registers nothing — the null-safety every other release
    /// primitive in the runtime carries, so a zero-initialised slot that was
    /// never assigned costs a no-op rather than a call through null.
    #[test]
    fn test_pushing_a_null_finalizer_target_is_a_no_op() {
        thread::spawn(|| {
            let before = axle_arena_finalizers_len();
            axle_arena_push_finalizer(ptr::null_mut(), record);
            assert_eq!(axle_arena_finalizers_len(), before);
            axle_arena_free_all();
        })
        .join()
        .unwrap();
    }
}
