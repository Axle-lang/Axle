//! The destructors an arena runs before it recycles the bytes under them.
//!
//! # Pipeline role
//!
//! A rewind is a bulk free: chunks go back to the freelist as raw bytes, and
//! nothing in [`super`] records what lived in them. That is the arena's
//! whole performance claim. This list is what lets a class whose teardown
//! *does* something be arena-resident anyway — not by recording what lived in
//! the chunks, but by recording the objects that asked.
//!
//! # Entry / exit invariants
//!
//! Entry: a `watermark` handed to [`axle_arena_run_finalizers_to`] comes from
//! an [`axle_arena_finalizers_len`] call on the same thread, taken at the mark
//! the rewind pairs with. Exit: the entries above that watermark have run,
//! most recent first, and are gone — so a second call with the same watermark
//! runs nothing twice.
//!
//! Every destructor runs **outside** the single-mutator state borrow: it is
//! user code and may allocate in this very arena.

use super::state::{with_state, ArenaState};
use super::ArenaFinalizer;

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
/// [`Finalization`](axle_hir_core::verdict::Finalization) is not `Trivial` asks. A program of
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
pub(super) fn run_finalizers_above(watermark: usize) {
    // SAFETY: top-level entry, no reentrancy — the split touches only the Vec.
    let pending = unsafe {
        with_state(|state| {
            let at = watermark.min(state.finalizers.len());
            state.finalizers.split_off(at)
        })
    };
    run_pending(pending);
}

/// Run every destructor a parked context's arena still holds, and drain them.
///
/// The list is a property of the *state*, not of the thread's live one: a
/// context that yielded with resources registered takes them with it, and a
/// state dropped without this call skips exactly the teardowns the list exists
/// to preserve — the same debt [`super::state::teardown`] settles for the
/// thread's own arena.
pub(super) fn run_all_finalizers(state: &mut ArenaState) {
    run_pending(core::mem::take(&mut state.finalizers));
}

/// Run a drained list, most recent first.
///
/// Drained before the first call, and run outside every state borrow: a
/// destructor is user code and may allocate in the very arena being rewound —
/// see [`axle_arena_run_finalizers_to`].
fn run_pending(pending: Vec<(*mut u8, ArenaFinalizer)>) {
    for (ptr, dtor) in pending.into_iter().rev() {
        // `dtor` is a safe `extern "C" fn` value resolved by codegen for the
        // class of the object at `ptr`; calling it needs no `unsafe` of its
        // own, and `ptr` was non-null when registered and lives in a chunk this
        // rewind has not yet popped.
        dtor(ptr);
    }
}
