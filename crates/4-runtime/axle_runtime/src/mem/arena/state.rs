//! This thread's arena, and the single-mutator borrow every entry point takes
//! to reach it.
//!
//! # Pipeline role
//!
//! The arena is per thread and reached through one door, [`with_state`]. What
//! it holds is the live chunk stack, the freelist a rewind pushes onto, the
//! over-chunk allocations that do not fit a chunk, and the destructors
//! [`super::finalizers`] runs before the bytes go back.
//!
//! # Entry / exit invariants
//!
//! Entry: **one mutator, no reentrancy.** [`with_state`] hands out a
//! `&mut ArenaState` for a closure's duration; a closure that re-entered it
//! would alias. Every caller is a top-level `extern "C"` entry point, which is
//! what makes that hold, and [`ArenaBorrowGuard`] turns a violation into a
//! debug-build failure rather than silent aliasing. A destructor is the one
//! piece of user code that runs near this table, and it runs *outside* the
//! borrow for exactly that reason.
//!
//! Exit: the slot carries no drop glue and is released explicitly by
//! [`teardown`], never by a thread-local destructor — see
//! [`crate::lazy_slot`] for what such a destructor costs at link time.

use std::alloc::Layout;

/// Carried by [`ArenaBorrowGuard`]'s counter, which is a debug-build guard —
/// so the import wears the same `cfg` the counter does, or a release build
/// warns on an import nothing reaches.
#[cfg(debug_assertions)]
use core::cell::Cell;

use super::chunk::ArenaChunk;
use crate::lazy_slot::LazySlot;

// ── State ─────────────────────────────────────────────────────────────────────

#[derive(Default)]
pub(super) struct ArenaState {
    /// Chunks currently in use (active chunk last).
    pub(super) chunks: Vec<ArenaChunk>,
    /// Chunks that were reset and are ready for reuse.
    pub(super) freelist: Vec<ArenaChunk>,
    /// "Big" allocations (size > CHUNK_SIZE) tracked for arena_reset.
    pub(super) big_allocs: Vec<(*mut u8, Layout)>,
    /// Objects in this arena whose teardown has to run before their bytes are
    /// recycled, oldest first — see [`axle_arena_push_finalizer`].
    ///
    /// Empty for the case the arena exists for. A bump allocator's whole claim
    /// is that reclaiming costs O(chunks) and not O(objects), so this list must
    /// never be the price of allocating: it is pushed **only** for a class
    /// whose destructor does something, and a program of plain data leaves it
    /// at zero length and pays one comparison at the rewind.
    pub(super) finalizers: Vec<(*mut u8, ArenaFinalizer)>,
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
    static ARENA: LazySlot<ArenaState> = const { LazySlot::new() };
}

#[cfg(debug_assertions)]
thread_local! {
    /// Dev-only reentrance counter. Bumped before invoking the
    /// `with_state` closure, decremented after. Surfaces an aliased
    /// `&mut ArenaState` immediately instead of relying on the doc
    /// comment alone (UB is undebuggable; an assert is loud).
    static ARENA_BORROW: Cell<u32> = const { Cell::new(0) };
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
pub(super) unsafe fn with_state<R>(f: impl FnOnce(&mut ArenaState) -> R) -> R {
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
    // `slot.clear()` alone is not the thread's whole debt. Dropping
    // `ArenaState` runs `ArenaChunk`'s destructor for the chunks, and nothing
    // else: `big_allocs` and `finalizers` hold plain `(*mut u8, _)` pairs, so
    // the `Vec`s give back their own buffers while the allocations they name
    // are never freed and the destructors they name never run. Both duties
    // belong to [`axle_arena_free_all`], which is what the exception path
    // already calls — a thread that ends normally owes exactly the same.
    super::axle_arena_free_all();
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

#[cfg(test)]
mod tests {
    use std::thread;

    use super::teardown;
    use crate::arena::{axle_arena_finalizers_len, axle_arena_push_finalizer};
    use core::sync::atomic::{AtomicU32, Ordering};

    /// Raised by [`record`], so a test can tell a finalizer that ran from one
    /// that was dropped with the list holding it.
    static RAN: AtomicU32 = AtomicU32::new(0);

    extern "C" fn record(_object: *mut u8) {
        RAN.fetch_add(1, Ordering::Relaxed);
    }

    /// Teardown is a thread's whole debt, not the part with drop glue.
    ///
    /// Dropping `ArenaState` runs `ArenaChunk`'s destructor and nothing else —
    /// `finalizers` holds plain `(*mut u8, fn)` pairs, so the `Vec` gives back
    /// its own buffer while the destructors it names never run. Without the
    /// `axle_arena_free_all` in [`teardown`] this counter stays at zero: the
    /// object's destructor is skipped on every thread that ends normally.
    ///
    /// On its own thread because the state under test is thread-local, and a
    /// teardown on the harness's thread would be observed by whatever runs
    /// next on it.
    #[test]
    fn test_teardown_runs_the_finalizers_the_thread_still_holds() {
        thread::spawn(|| {
            RAN.store(0, Ordering::Relaxed);
            let mut object = 0u8;
            axle_arena_push_finalizer(&mut object, record);
            assert_eq!(axle_arena_finalizers_len(), 1, "the push did not land");

            teardown();

            assert_eq!(
                RAN.load(Ordering::Relaxed),
                1,
                "a registered destructor was dropped instead of run"
            );
            assert_eq!(
                axle_arena_finalizers_len(),
                0,
                "the list survived the teardown that should have drained it"
            );
        })
        .join()
        .expect("the arena thread");
    }
}
