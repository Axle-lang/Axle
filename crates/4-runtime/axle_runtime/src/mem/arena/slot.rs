//! The arena a context carries with it, parked while it is not the one running.
//!
//! # Pipeline role
//!
//! The inlined arena fast path accumulates into five LLVM globals, and a rewind
//! reclaims chunks those globals name. A thread has one set of both, so a
//! context that yields without giving them up leaves its objects in the very
//! state the next context accumulates into: the next one's rewind pops the
//! chunk the parked context lives in and runs its registered destructors above
//! the parked context's mark, tearing down objects its owner still holds.
//!
//! A [`TaskContext`](crate::task::tcb::TaskContext) carries one word the switch
//! leaves untouched — `ctx_extra` — and this module puts an `ArenaSlot` there.
//! The slot holds both halves of that context's arena:
//!
//! * the **blob** — the five globals as the program spells them. Opaque here:
//!   its layout belongs to the program that emits it, and the four operations
//!   that mint, save, load and release one are the program's own `internal`
//!   functions, registered once at start-up through
//!   [`axle_arena_ops_register`]. An unregistered runtime keeps [`NOOPS`], so
//!   the state half still moves and nothing dereferences a null blob.
//! * the **state** — the chunks, freelist, big allocations and finalizers of
//!   [`super::state`].
//!
//! Both move on every switch, because either alone is corrupt: a globals-only
//! swap hands the incoming context a bump cursor into the outgoing one's chunk
//! table, and a state-only swap hands it a cursor into chunks the outgoing one
//! has since handed to the freelist.
//!
//! # Entry / exit invariants
//!
//! Entry: a switch is between exactly two contexts of one thread — the one
//! leaving and the one entering, each owning its own slot, never the same one
//! twice. Exit: the live arena belongs to the context now running, and the
//! other's sits parked on its own slot. Nothing else writes either half.
//!
//! A thread's own frame is a context like any other: its slot is minted at the
//! first switch-in, so the frame that hosts tasks has somewhere to keep its
//! arena while a task runs on its stack, and a task that hosts another restores
//! the enclosing one by the same mechanism.

use core::cell::Cell;
use core::ffi::c_void;
use core::mem;
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};
use std::alloc::dealloc;

use crate::lazy_slot::LazySlot;

use super::finalizers::run_all_finalizers;
use super::state::{install_active, take_active, ArenaState};

// ── The program's half: four operations over an opaque blob ──────────────────

/// The operations a program offers over one arena blob, as the four function
/// pointers it registers.
///
/// A table rather than four independent symbols: the runtime holds one pointer
/// into a layout it cannot read, so the four operations over that layout travel
/// together and a program cannot register half of them.
#[derive(Clone, Copy)]
struct ArenaOps {
    /// Reserve one zeroed blob, or abort — never null for a registered table.
    blob_new: extern "C" fn() -> *mut u8,
    /// Move the live arena globals into `blob`.
    save: extern "C" fn(*mut u8),
    /// Move `blob`'s arena globals back into the live state.
    load: extern "C" fn(*mut u8),
    /// Hand one blob back.
    release: extern "C" fn(*mut u8),
}

/// The table a runtime with no program behind it reads: no blob, and nothing to
/// do with one.
///
/// This crate's tests and an embedder calling in before registration have no
/// blob to offer, and neither may be refused the switch — the state half moves
/// regardless. So the default is no-ops, not an error or a test stand-in.
///
/// **No-op is the unsafe direction** for a program that has arena globals: the
/// chunk table would move while the globals stayed. The compiler closes it — a
/// program whose HIR allocates in the arena (`HirProgram::uses_arena`)
/// registers its operations before any user statement runs.
const NOOPS: ArenaOps = ArenaOps {
    blob_new: no_blob,
    save: ignore_blob,
    load: ignore_blob,
    release: ignore_blob,
};

extern "C" fn no_blob() -> *mut u8 {
    ptr::null_mut()
}

extern "C" fn ignore_blob(_blob: *mut u8) {}

/// The registered table, or null before [`axle_arena_ops_register`] has run.
static OPS: AtomicPtr<ArenaOps> = AtomicPtr::new(ptr::null_mut());

/// Hand the runtime the four operations that move the inlined arena globals in
/// and out of the execution context they belong to.
///
/// Called once from the generated program's prologue, before any user statement
/// runs. The addresses are the program's own `internal` functions over a layout
/// only the program spells.
///
/// The table is leaked: it must outlive any reader, and a table freed on a
/// second registration could be one another thread is copying. A repeat leaks
/// one table, bounded by the calls of a symbol user source cannot name.
#[no_mangle]
pub extern "C" fn axle_arena_ops_register(
    blob_new: extern "C" fn() -> *mut u8,
    save: extern "C" fn(*mut u8),
    load: extern "C" fn(*mut u8),
    release: extern "C" fn(*mut u8),
) {
    let table: &'static ArenaOps = Box::leak(Box::new(ArenaOps {
        blob_new,
        save,
        load,
        release,
    }));
    OPS.store((table as *const ArenaOps).cast_mut(), Ordering::Release);
}

/// The registered table, or [`NOOPS`].
fn ops() -> ArenaOps {
    let table = OPS.load(Ordering::Acquire);
    if table.is_null() {
        return NOOPS;
    }
    // SAFETY: the pointer is either null or a `Box::leak`ed table that lives for
    // the process, published with `Release` and read with `Acquire`. `ArenaOps`
    // is `Copy`, so this reads the four pointers out and never holds a reference
    // a concurrent registration could invalidate.
    unsafe { *table }
}

// ── The context's half: one slot per context ─────────────────────────────────

/// One context's arena while that context is not the one running.
///
/// Dropping it settles what the context still owes — its registered
/// destructors, then its over-chunk allocations — and hands its blob back. The
/// chunks settle themselves (an `ArenaChunk` frees its own buffer); the
/// `big_allocs` and `finalizers` pairs do not, so the drop runs them, as
/// [`super::state::teardown`] does for a thread.
pub(crate) struct ArenaSlot {
    /// The program's blob, or null when its ops table answers no blob.
    blob: *mut u8,
    /// The chunks, big allocations and finalizers this context accumulated.
    state: ArenaState,
}

impl Drop for ArenaSlot {
    fn drop(&mut self) {
        run_all_finalizers(&mut self.state);
        for (ptr, layout) in self.state.big_allocs.drain(..) {
            // SAFETY: the pair was produced by `alloc` in the runtime's
            // `big_alloc` and is released exactly once, here.
            unsafe { dealloc(ptr, layout) };
        }
        if !self.blob.is_null() {
            (ops().release)(self.blob);
        }
    }
}

thread_local! {
    /// The slot of this thread's own frame, minted on its first switch-in.
    ///
    /// Not on the frame's [`TaskContext`](crate::task::tcb::TaskContext): the
    /// carrier rebuilds that context at every switch site, so it would hold
    /// whichever slot was written last rather than this frame's.
    static CARRIER_SLOT: LazySlot<ArenaSlot> = const { LazySlot::new() };

    /// The slot of the context running now, or null before the first switch.
    static CURRENT: Cell<*mut ArenaSlot> = const { Cell::new(ptr::null_mut()) };
}

/// A slot with nothing parked on it, and a fresh blob if the program offers
/// one.
fn fresh_slot() -> ArenaSlot {
    ArenaSlot {
        blob: (ops().blob_new)(),
        state: ArenaState::empty(),
    }
}

/// The slot of the context running now, minting this frame's on first use.
///
/// Minted **unconditionally** at the first switch: a slot minted on demand
/// would be minted by the context that found it missing, when this frame's
/// arena is already live with nowhere left to park it.
pub(crate) fn current_or_mint() -> *mut ArenaSlot {
    let mut slot = CURRENT.with(Cell::get);
    if slot.is_null() {
        // The raw pointer outlives the closure: the `LazySlot`'s `Box` is
        // released only by `teardown`, and this thread is its only owner.
        slot = CARRIER_SLOT.with(|carrier| carrier.with(fresh_slot, |s| s as *mut ArenaSlot));
        CURRENT.with(|current| current.set(slot));
    }
    slot
}

/// The slot the context at `extra` carries, minted on first use and stored
/// back.
///
/// `extra` addresses a context's `ctx_extra`, live on both sides of a switch,
/// so the incoming side finds the slot the outgoing side parked.
///
/// # Safety
///
/// `extra` must address a live `*mut c_void` — a `TaskContext::ctx_extra`, whose
/// storage outlives every switch of the context it belongs to.
pub(crate) unsafe fn slot_of(extra: *mut *mut c_void) -> *mut ArenaSlot {
    // SAFETY: the caller guarantees `extra` is a live field address.
    let existing: *mut ArenaSlot = unsafe { (*extra).cast() };
    if !existing.is_null() {
        return existing;
    }
    let fresh = Box::into_raw(Box::new(fresh_slot()));
    // SAFETY: as above; the context that owns this field is not running, so
    // nothing else writes it.
    unsafe { *extra = fresh.cast() };
    fresh
}

/// Hand the live arena to `out` and install `incoming`'s in its place.
///
/// The order is load-bearing: `out` takes the live globals and state before
/// `incoming`'s become live. Reversed, a read between the two would see one
/// context's cursor against another's chunk table.
///
/// The **state** is parked even with no ops table registered: only the
/// program's five words ride the blob, and no path dereferences a null one.
pub(crate) fn switch_arena(out: *mut ArenaSlot, incoming: *mut ArenaSlot) {
    debug_assert!(
        out != incoming,
        "a switch is between two contexts, each owning its own arena slot"
    );
    let table = ops();
    // SAFETY: the caller passes the incoming context's slot and the outgoing
    // context's slot, both this thread's and neither reachable from the other
    // side of the switch that follows: each is parked on a context that is
    // suspended, and the running context is the one this call is leaving.
    unsafe {
        let leaving = &mut *out;
        let entering = &mut *incoming;
        if !leaving.blob.is_null() {
            (table.save)(leaving.blob);
        }
        leaving.state = take_active();
        install_active(mem::take(&mut entering.state));
        if !entering.blob.is_null() {
            (table.load)(entering.blob);
        }
    }
    CURRENT.with(|current| current.set(incoming));
}

/// Put the live arena globals back to their empty state — what a thread whose
/// chunks were all freed must do before any inlined fast path reads them again.
///
/// The program's globals are reachable only through its own operations, so
/// this loads a freshly reserved blob — zeroed, which is the empty arena — and
/// hands it back. With no table registered there are no globals to reset.
pub(crate) fn clear_live_globals() {
    let table = ops();
    let blob = (table.blob_new)();
    if blob.is_null() {
        return;
    }
    (table.load)(blob);
    (table.release)(blob);
}

/// Release the slot the context at `extra` carries, and clear the field.
///
/// Called when the task's block is dropped — on finish, or at thread end when
/// the task table releases a block still parked: the block holds the only copy
/// of the slot's address.
///
/// # Safety
///
/// As [`slot_of`]; the context must have stopped running, so that the slot
/// parked on it is its own and not the live one.
pub(crate) unsafe fn release_slot(extra: *mut *mut c_void) {
    // SAFETY: the caller guarantees `extra` is a live field address.
    let slot: *mut ArenaSlot = unsafe { (*extra).cast() };
    if slot.is_null() {
        return;
    }
    // Cleared before the drop, so a second release finds null rather than a
    // pointer it would free twice.
    // SAFETY: the caller guarantees `extra` is a live field address this
    // thread may write; the read above ended before this write.
    unsafe { *extra = ptr::null_mut() };
    // SAFETY: `slot` came from `Box::into_raw` in `slot_of`, it was parked on a
    // context that has stopped running, and it is unreachable from here on.
    drop(unsafe { Box::from_raw(slot) });
}

/// Hand back this thread's own frame slot.
///
/// Called at the end of a thread the runtime spawned, after the task table —
/// and with it every parked task's slot — is released. Idempotent, and a no-op
/// on a thread that never switched.
pub(crate) fn teardown() {
    CURRENT.with(|current| current.set(ptr::null_mut()));
    CARRIER_SLOT.with(|carrier| carrier.clear());
}

#[cfg(test)]
mod tests {
    use core::ptr::addr_of_mut;

    use crate::arena::state::with_state;
    use crate::handle_bind::{mint_handle, HandleOwner};
    use crate::stack::block::{Stack, StackLayout};
    use crate::task::tcb::{TaskBody, TaskControlBlock, TaskIdentity};
    use crate::thread;
    use crate::thread_teardown;

    use super::*;

    thread_local! {
        /// The five words of a program's blob, standing in for the LLVM globals
        /// codegen emits: a `save` moves them into the blob, a `load` moves them
        /// back, and the pair is an involution.
        static GLOBALS: Cell<[i64; 5]> = const { Cell::new([0; 5]) };
    }

    /// Blob word count, spelled by the test's own `blob_new` — the program's
    /// layout is opaque to the runtime, so only the program can say it.
    const WORDS: usize = 5;

    extern "C" fn test_blob_new() -> *mut u8 {
        Box::into_raw(Box::new([0i64; WORDS])).cast::<u8>()
    }

    extern "C" fn test_save(blob: *mut u8) {
        // SAFETY: `blob` came from `test_blob_new` and is live; the test body is
        // single-threaded, so no other borrow of it is live.
        let words = unsafe { &mut *blob.cast::<[i64; WORDS]>() };
        *words = GLOBALS.with(Cell::get);
    }

    extern "C" fn test_load(blob: *mut u8) {
        // SAFETY: as in `test_save`.
        let words = unsafe { *blob.cast::<[i64; WORDS]>() };
        GLOBALS.with(|g| g.set(words));
    }

    extern "C" fn test_release(blob: *mut u8) {
        // SAFETY: the blob is a `Box<[i64; WORDS]>` from `test_blob_new` and is
        // released exactly once.
        drop(unsafe { Box::from_raw(blob.cast::<[i64; WORDS]>()) });
    }

    /// How many destructors the live arena has registered — the marker this
    /// test can tell one context's arena from another's by.
    fn live_finalizers() -> usize {
        // SAFETY: a test body, no other borrow of the state live.
        unsafe { with_state(|state| state.finalizers.len()) }
    }

    /// Park one context's arena and bring the other's back.
    ///
    /// Asserted over **both** halves at once: a test reading one half alone
    /// cannot tell a correct swap from a broken one.
    #[test]
    fn test_switch_arena_parks_one_contexts_arena_and_restores_the_others() {
        extern "C" fn counts(_object: *mut u8) {}

        // Registered, since `switch_arena` reads the registered table: the no-op
        // default would leave the five words in the cell no swap can fail.
        axle_arena_ops_register(test_blob_new, test_save, test_load, test_release);
        let table = ops();
        let mut left = ArenaSlot {
            blob: (table.blob_new)(),
            state: ArenaState::default(),
        };
        let mut right = ArenaSlot {
            blob: (table.blob_new)(),
            state: ArenaState::default(),
        };

        // The left context runs, holding one registered destructor.
        left.state.finalizers.push((ptr::null_mut(), counts));
        install_active(mem::take(&mut left.state));
        GLOBALS.with(|g| g.set([10, 20, 30, 40, 50]));
        assert_eq!(live_finalizers(), 1);

        // The right context's arena, waiting to be installed.
        right.state.finalizers.push((ptr::null_mut(), counts));
        right.state.finalizers.push((ptr::null_mut(), counts));

        switch_arena(addr_of_mut!(left), addr_of_mut!(right));
        // `right` holds the two destructors its own state carried, and `left`'s
        // five words are the ones parked — a swap of one half alone leaves this
        // pair mismatched.
        assert_eq!(live_finalizers(), 2, "the entering context's own arena");
        GLOBALS.with(|g| g.set([60, 70, 80, 90, 100]));

        switch_arena(addr_of_mut!(right), addr_of_mut!(left));
        assert_eq!(
            live_finalizers(),
            1,
            "the leaving context's arena came home"
        );
        assert_eq!(
            GLOBALS.with(Cell::get),
            [10, 20, 30, 40, 50],
            "…and so did the five words it was bumping"
        );

        // Both slots drop here: `ArenaSlot::drop` runs the registered destructor
        // and hands the blob back.
        left.state = take_active();
        assert_eq!(left.state.finalizers.len(), 1);
    }

    /// The no-op table answers a null blob and does nothing with one, so a
    /// runtime with no program behind it still switches: the state half moves
    /// and no path dereferences null.
    #[test]
    fn test_the_noop_table_answers_no_blob_and_ignores_one() {
        assert!((NOOPS.blob_new)().is_null());
        (NOOPS.save)(ptr::null_mut());
        (NOOPS.load)(ptr::null_mut());
        (NOOPS.release)(ptr::null_mut());

        let mut left = ArenaSlot {
            blob: (NOOPS.blob_new)(),
            state: ArenaState::default(),
        };
        let mut right = ArenaSlot {
            blob: (NOOPS.blob_new)(),
            state: ArenaState::default(),
        };
        switch_arena(addr_of_mut!(left), addr_of_mut!(right));
        switch_arena(addr_of_mut!(right), addr_of_mut!(left));
        assert!(left.blob.is_null() && right.blob.is_null());
    }

    /// A context's slot is minted once and stored on it, and releasing it clears
    /// the field — the null-safety that makes a second release a no-op rather
    /// than a double free.
    #[test]
    fn test_slot_of_mints_once_and_release_clears_the_field() {
        let mut extra: *mut c_void = ptr::null_mut();
        let field: *mut *mut c_void = addr_of_mut!(extra);
        // SAFETY: `field` addresses this test's own live word.
        let first = unsafe { slot_of(field) };
        // SAFETY: as above.
        let second = unsafe { slot_of(field) };
        assert_eq!(
            first, second,
            "a context carries one slot, not one per call"
        );
        // SAFETY: `first` came from `Box::into_raw` in `slot_of` and is parked
        // on this test's word.
        unsafe { release_slot(field) };
        assert!(extra.is_null(), "release clears the field it freed");
        // SAFETY: null, so a second release is the no-op it must be.
        unsafe { release_slot(field) };
    }

    /// A task parked with a registered destructor has that destructor run by the
    /// thread-end path, not only by a task that finishes.
    ///
    /// No finish edge reaches a task whose waker never fires, so the block's
    /// drop, when the task table is cleared, is the only thing that settles it.
    #[test]
    fn test_a_parked_tasks_registered_destructor_runs_at_thread_end() {
        extern "C" fn noop(_arg: *mut u8) -> i64 {
            0
        }

        thread_local! {
            /// Set by the parked context's registered destructor.
            static RAN: Cell<bool> = const { Cell::new(false) };
        }
        extern "C" fn ran(_object: *mut u8) {
            RAN.with(|flag| flag.set(true));
        }

        std::thread::spawn(|| {
            let stack = Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack");
            let mut block = TaskControlBlock::prepare(
                TaskIdentity::new("parked", 41),
                stack,
                TaskBody {
                    entry: noop,
                    arg: ptr::null_mut(),
                },
                crate::task_side::resume_into_task,
            )
            .expect("the platform prepares a task");
            // The slot the first switch-in mints, holding a destructor
            // registered before the task yielded.
            // SAFETY: `block` is this test's own `Box`, alive and shared with
            // nobody, so the field address is live.
            let slot = unsafe { slot_of(addr_of_mut!(block.context.ctx_extra)) };
            // SAFETY: the slot was just minted and parked on this block; nothing
            // else borrows its state, and the pair names this thread's arena.
            unsafe { (*slot).state.finalizers.push((ptr::null_mut(), ran)) };

            let handle = mint_handle(HandleOwner::current());
            thread::file_into_tasks(|tasks| tasks.insert_stackful(handle, block));

            thread_teardown::run();

            assert!(
                RAN.with(Cell::get),
                "a parked task's block releases its arena slot when the table drops it"
            );
        })
        .join()
        .expect("the thread-end path completes");
    }
}
