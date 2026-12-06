//! Per-context slots: minting, stability, what a switch parks and what dropping
//! a parked slot settles.
//!
//! A context's slot lives on its `ctx_extra` word; the tests stand in for a
//! task with a local `*mut c_void`. No ops table is registered here (the
//! process-wide table belongs to the slot module's own tests), so no blob
//! moves, only the state half the runtime owns.

use core::cell::RefCell;
use core::ffi::c_void;
use core::ptr;
use core::ptr::addr_of_mut;

use super::chunk::{ALIGN, CHUNK_SIZE};
use super::tests_support::{on_fresh_thread, pool_counts, PoolCounts};
use super::{
    axle_arena_allocate, axle_arena_finalizers_len, axle_arena_free_all, axle_arena_push_finalizer,
    current_or_mint, release_slot, slot_of, switch_arena, teardown,
};

/// A small legacy request.
const SMALL: usize = 64;
/// The empty arena's tables.
const EMPTY_POOL: PoolCounts = PoolCounts {
    chunks: 0,
    freelist: 0,
    bigs: 0,
};

thread_local! {
    /// Tags in the order their finalizers ran.
    static LOG: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Log the tag byte behind `object`.
extern "C" fn record(object: *mut u8) {
    // SAFETY: every registration here points at a live `Box<u8>`.
    let tag = unsafe { *object };
    LOG.with(|log| log.borrow_mut().push(tag));
}

/// A context's `ctx_extra` word, as the slot calls address it.
struct Context {
    extra: *mut c_void,
}

impl Context {
    fn new() -> Self {
        Self {
            extra: ptr::null_mut(),
        }
    }

    /// The word's address, the way a task block hands it over.
    fn field(&mut self) -> *mut *mut c_void {
        addr_of_mut!(self.extra)
    }
}

/// One mint is stored on the word and every later call answers the same
/// pointer.
#[test]
fn test_slots_slot_of_mints_once_and_stores_the_pointer_on_the_context() {
    on_fresh_thread(|| {
        let mut context = Context::new();
        // SAFETY: `field` addresses this test's own live word.
        let first = unsafe { slot_of(context.field()) };
        // SAFETY: as above.
        let second = unsafe { slot_of(context.field()) };
        assert!(!first.is_null());
        assert_eq!(first, second);
        assert_eq!(context.extra, first.cast::<c_void>());
        // SAFETY: parked on this test's word, never switched in.
        unsafe { release_slot(context.field()) };
    });
}

/// Two contexts never share a slot.
#[test]
fn test_slots_distinct_contexts_get_distinct_slots() {
    on_fresh_thread(|| {
        let (mut left, mut right) = (Context::new(), Context::new());
        // SAFETY: each field is a live word of its own.
        let (a, b) = unsafe { (slot_of(left.field()), slot_of(right.field())) };
        assert_ne!(a, b);
        assert_ne!(left.extra, right.extra);
        // SAFETY: neither slot was switched in.
        unsafe {
            release_slot(left.field());
            release_slot(right.field());
        }
    });
}

/// Releasing a context that never minted is a no-op that leaves the word null.
#[test]
fn test_slots_release_of_an_unminted_context_is_a_no_op() {
    on_fresh_thread(|| {
        let mut context = Context::new();
        // SAFETY: a live word holding null.
        unsafe { release_slot(context.field()) };
        assert!(context.extra.is_null());
    });
}

/// The carrier frame's slot is minted at the first call and stable afterwards;
/// teardown releases it and a later call mints a usable one again.
#[test]
fn test_slots_current_or_mint_is_stable_until_teardown() {
    on_fresh_thread(|| {
        let first = current_or_mint();
        assert!(!first.is_null());
        assert_eq!(current_or_mint(), first);
        teardown();
        assert!(!current_or_mint().is_null());
        teardown();
    });
}

/// A switch installs the incoming context as current, and switching back
/// restores the carrier: `current_or_mint` follows each step.
#[test]
fn test_slots_current_follows_the_context_a_switch_installs() {
    on_fresh_thread(|| {
        let mut task = Context::new();
        let carrier = current_or_mint();
        // SAFETY: a live word of this test.
        let task_slot = unsafe { slot_of(task.field()) };
        switch_arena(carrier, task_slot);
        assert_eq!(current_or_mint(), task_slot);
        switch_arena(task_slot, carrier);
        assert_eq!(current_or_mint(), carrier);
        // SAFETY: the task slot is parked, not running.
        unsafe { release_slot(task.field()) };
        teardown();
    });
}

/// Each context owns its chunks. A allocates 64 bytes at its chunk base; B
/// starts empty and takes a chunk of its own; switching back finds A's chunk
/// and the legacy cursor resumes at +64.
#[test]
fn test_slots_a_switch_parks_one_contexts_chunks_and_restores_them() {
    on_fresh_thread(|| {
        let (mut a_context, mut b_context) = (Context::new(), Context::new());
        // SAFETY: live words of this test.
        let (a, b) = unsafe { (slot_of(a_context.field()), slot_of(b_context.field())) };
        let a_first = axle_arena_allocate(SMALL);
        switch_arena(a, b);
        assert_eq!(pool_counts(), EMPTY_POOL, "B starts with an empty arena");
        let b_first = axle_arena_allocate(SMALL);
        assert_eq!(pool_counts().chunks, 1);
        let b_chunk = b_first as usize..b_first as usize + CHUNK_SIZE;
        assert!(!b_chunk.contains(&(a_first as usize)));
        switch_arena(b, a);
        assert_eq!(pool_counts().chunks, 1);
        assert_eq!(
            axle_arena_allocate(SMALL) as usize,
            a_first as usize + SMALL
        );
        axle_arena_free_all();
        // SAFETY: both slots are parked on this test's words.
        unsafe {
            release_slot(a_context.field());
            release_slot(b_context.field());
        }
    });
}

/// Big allocations travel with their context: A's one big is invisible while B
/// runs, and back when A is restored.
#[test]
fn test_slots_a_switch_parks_the_big_allocations_too() {
    on_fresh_thread(|| {
        let (mut a_context, mut b_context) = (Context::new(), Context::new());
        // SAFETY: live words of this test.
        let (a, b) = unsafe { (slot_of(a_context.field()), slot_of(b_context.field())) };
        assert!(!axle_arena_allocate(CHUNK_SIZE + 1).is_null());
        assert_eq!(pool_counts().bigs, 1);
        switch_arena(a, b);
        assert_eq!(pool_counts().bigs, 0);
        switch_arena(b, a);
        assert_eq!(pool_counts().bigs, 1);
        axle_arena_free_all();
        // SAFETY: both slots are parked.
        unsafe {
            release_slot(a_context.field());
            release_slot(b_context.field());
        }
    });
}

/// Finalizers travel with their context: A registers tags 1 and 2, B runs
/// with none, and dropping A's parked slot runs them newest first (2, 1).
#[test]
fn test_slots_dropping_a_parked_slot_runs_its_finalizers_lifo() {
    on_fresh_thread(|| {
        let (mut a_context, mut b_context) = (Context::new(), Context::new());
        // SAFETY: live words of this test.
        let (a, b) = unsafe { (slot_of(a_context.field()), slot_of(b_context.field())) };
        let mut first = Box::new(1u8);
        let mut second = Box::new(2u8);
        axle_arena_push_finalizer(&mut *first, record);
        axle_arena_push_finalizer(&mut *second, record);
        switch_arena(a, b);
        assert_eq!(axle_arena_finalizers_len(), 0, "B holds none of A's");
        assert!(LOG.with(|log| log.borrow().is_empty()));
        // SAFETY: A is parked on this test's word.
        unsafe { release_slot(a_context.field()) };
        assert_eq!(LOG.with(|log| log.borrow().clone()), vec![2, 1]);
        assert!(a_context.extra.is_null());
        axle_arena_free_all();
        // SAFETY: B is the running context's slot but nothing reads it again.
        unsafe { release_slot(b_context.field()) };
    });
}

/// The finalizers A parked are not the live ones: a switch must not run or
/// drop them; they are intact when A comes back (length 2, log empty).
#[test]
fn test_slots_a_switch_back_returns_the_parked_finalizers_unrun() {
    on_fresh_thread(|| {
        let (mut a_context, mut b_context) = (Context::new(), Context::new());
        // SAFETY: live words of this test.
        let (a, b) = unsafe { (slot_of(a_context.field()), slot_of(b_context.field())) };
        let mut first = Box::new(1u8);
        let mut second = Box::new(2u8);
        axle_arena_push_finalizer(&mut *first, record);
        axle_arena_push_finalizer(&mut *second, record);
        switch_arena(a, b);
        switch_arena(b, a);
        assert_eq!(axle_arena_finalizers_len(), 2);
        assert!(LOG.with(|log| log.borrow().is_empty()));
        axle_arena_free_all();
        // SAFETY: both slots are parked.
        unsafe {
            release_slot(a_context.field());
            release_slot(b_context.field());
        }
    });
}

/// Alignment of a chunk-backed pointer survives a switch round trip.
#[test]
fn test_slots_allocations_after_a_round_trip_stay_aligned() {
    on_fresh_thread(|| {
        let (mut a_context, mut b_context) = (Context::new(), Context::new());
        // SAFETY: live words of this test.
        let (a, b) = unsafe { (slot_of(a_context.field()), slot_of(b_context.field())) };
        axle_arena_allocate(1);
        switch_arena(a, b);
        switch_arena(b, a);
        assert_eq!(axle_arena_allocate(1) as usize % ALIGN, 0);
        axle_arena_free_all();
        // SAFETY: both slots are parked.
        unsafe {
            release_slot(a_context.field());
            release_slot(b_context.field());
        }
    });
}
