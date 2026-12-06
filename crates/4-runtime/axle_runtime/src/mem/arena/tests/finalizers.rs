//! Finalizers: exactly-once, LIFO, watermarks, reentrancy and teardown.
//!
//! Every destructor runs after the list is drained and outside the state
//! borrow. The recorder is thread-local because the arena it observes is, and
//! each test body runs on its own thread, so no test sees another's log.

use core::cell::{Cell, RefCell};
use core::ptr;

use super::chunk::{ALIGN, CHUNK_SIZE};
use super::finalizers::run_all_finalizers;
use super::state::ArenaState;
use super::tests_support::{on_fresh_thread, pool_counts, InlineArena, PoolCounts};
use super::{
    axle_arena_allocate, axle_arena_finalizers_len, axle_arena_free_all, axle_arena_push_finalizer,
    axle_arena_run_finalizers_to, teardown, ArenaFinalizer,
};

/// Tag of the object stored in arena memory by the read-before-rewind test.
const ARENA_TAG: u8 = 0x42;
/// A legacy-allocation request issued from inside a finalizer.
const FINALIZER_REQUEST: usize = 32;
/// Watermark below every registration.
const NEGATIVE_WATERMARK: i64 = -5;
/// Watermark above every registration.
const HUGE_WATERMARK: i64 = 99;

thread_local! {
    /// Tags in the order their finalizers ran.
    static LOG: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// An object a finalizer registers while the list is being run.
    static LATE_OBJECT: Cell<*mut u8> = const { Cell::new(ptr::null_mut()) };
    /// What a finalizer allocated.
    static ALLOCATED: Cell<*mut u8> = const { Cell::new(ptr::null_mut()) };
    /// The pool a finalizer saw while it ran.
    static OBSERVED: Cell<Option<PoolCounts>> = const { Cell::new(None) };
}

/// Log the tag byte behind `object`.
extern "C" fn record(object: *mut u8) {
    // SAFETY: every registration in this file points at a live `Box<u8>` or
    // arena byte that outlives the run.
    let tag = unsafe { *object };
    LOG.with(|log| log.borrow_mut().push(tag));
}

/// Log, then register one more object while the list is being run.
extern "C" fn registers_another(object: *mut u8) {
    record(object);
    axle_arena_push_finalizer(LATE_OBJECT.with(Cell::get), record);
}

/// Allocate from the arena that is being run.
extern "C" fn allocates_small(object: *mut u8) {
    record(object);
    ALLOCATED.with(|cell| cell.set(axle_arena_allocate(FINALIZER_REQUEST)));
}

/// Allocate an over-chunk block from the arena that is being run.
extern "C" fn allocates_big(object: *mut u8) {
    record(object);
    ALLOCATED.with(|cell| cell.set(axle_arena_allocate(CHUNK_SIZE + 1)));
}

/// Remember the pool as it stands while the destructor runs.
extern "C" fn observes_pool(_object: *mut u8) {
    OBSERVED.with(|cell| cell.set(Some(pool_counts())));
}

fn log() -> Vec<u8> {
    LOG.with(|log| log.borrow().clone())
}

/// Register a boxed tag with `dtor`; the box must stay alive for the test.
fn register_with(tag: u8, dtor: ArenaFinalizer) -> Box<u8> {
    let mut object = Box::new(tag);
    axle_arena_push_finalizer(&mut *object, dtor);
    object
}

/// Register a boxed tag with the plain recorder.
fn register(tag: u8) -> Box<u8> {
    register_with(tag, record)
}

/// One registration runs once: a second run over the same watermark finds the
/// list drained and logs nothing more.
#[test]
fn test_finalizers_a_registration_runs_exactly_once() {
    on_fresh_thread(|| {
        let _object = register(1);
        axle_arena_run_finalizers_to(0);
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![1]);
        assert_eq!(axle_arena_finalizers_len(), 0);
    });
}

/// Registered 1, 2, 3, 4 -> run order 4, 3, 2, 1.
#[test]
fn test_finalizers_run_most_recent_first() {
    on_fresh_thread(|| {
        let _objects: Vec<Box<u8>> = (1..=4).map(register).collect();
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![4, 3, 2, 1]);
    });
}

/// The length follows pushes (1, 2, 3) and runs (down to 2, 1, 0 as the
/// watermark drops).
#[test]
fn test_finalizers_length_grows_with_pushes_and_shrinks_with_runs() {
    on_fresh_thread(|| {
        assert_eq!(axle_arena_finalizers_len(), 0);
        let _objects: Vec<Box<u8>> = (1..=3)
            .map(|tag| {
                let object = register(tag);
                assert_eq!(axle_arena_finalizers_len(), i64::from(tag));
                object
            })
            .collect();
        for watermark in (0..3).rev() {
            axle_arena_run_finalizers_to(watermark);
            assert_eq!(axle_arena_finalizers_len(), watermark);
        }
    });
}

/// Watermark 1 over [1, 2, 3] runs 3 then 2 and leaves 1; the later run to 0
/// adds only 1.
#[test]
fn test_finalizers_the_watermark_runs_only_entries_above_it() {
    on_fresh_thread(|| {
        let _first = register(1);
        let watermark = axle_arena_finalizers_len();
        let _second = register(2);
        let _third = register(3);
        axle_arena_run_finalizers_to(watermark);
        assert_eq!(log(), vec![3, 2]);
        assert_eq!(axle_arena_finalizers_len(), 1);
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![3, 2, 1]);
    });
}

/// A watermark equal to the length, or above it, runs nothing; thread shutdown
/// then runs both, newest first.
#[test]
fn test_finalizers_a_watermark_at_or_above_the_length_runs_nothing() {
    on_fresh_thread(|| {
        let _first = register(1);
        let _second = register(2);
        axle_arena_run_finalizers_to(axle_arena_finalizers_len());
        axle_arena_run_finalizers_to(HUGE_WATERMARK);
        assert!(log().is_empty());
        assert_eq!(axle_arena_finalizers_len(), 2);
        axle_arena_free_all();
        assert_eq!(log(), vec![2, 1]);
    });
}

/// A negative watermark clamps to zero, so everything runs.
#[test]
fn test_finalizers_a_negative_watermark_runs_everything() {
    on_fresh_thread(|| {
        let _first = register(1);
        let _second = register(2);
        axle_arena_run_finalizers_to(NEGATIVE_WATERMARK);
        assert_eq!(log(), vec![2, 1]);
    });
}

/// A null object between real ones registers nothing: the length counts only
/// the two real entries and no null is ever passed to a destructor.
#[test]
fn test_finalizers_a_null_object_is_skipped_among_real_ones() {
    on_fresh_thread(|| {
        let _first = register(1);
        axle_arena_push_finalizer(ptr::null_mut(), record);
        let _second = register(2);
        assert_eq!(axle_arena_finalizers_len(), 2);
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![2, 1]);
    });
}

/// Outer registers 1 (watermark 1), middle 2 (watermark 2), inner 3. The inner
/// frame's exit runs [3]; the middle's runs [2]; the outer's runs [1].
#[test]
fn test_finalizers_nested_frames_each_run_only_their_own() {
    on_fresh_thread(|| {
        let _outer = register(1);
        let outer_mark = axle_arena_finalizers_len();
        let _middle = register(2);
        let middle_mark = axle_arena_finalizers_len();
        let _inner = register(3);
        axle_arena_run_finalizers_to(middle_mark);
        assert_eq!(log(), vec![3]);
        axle_arena_run_finalizers_to(outer_mark);
        assert_eq!(log(), vec![3, 2]);
        assert_eq!(axle_arena_finalizers_len(), 1);
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![3, 2, 1]);
    });
}

/// A destructor that registers another does not deadlock and is not run in the
/// same pass (the list was already drained): after the pass the new entry is
/// pending (length 1) and the log holds only the first tag; a second pass
/// runs it.
#[test]
fn test_finalizers_a_destructor_registering_another_defers_it_to_the_next_pass() {
    on_fresh_thread(|| {
        let late = Box::new(9u8);
        LATE_OBJECT.with(|cell| cell.set(&*late as *const u8 as *mut u8));
        let _first = register_with(1, registers_another);
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![1]);
        assert_eq!(axle_arena_finalizers_len(), 1);
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![1, 9]);
        assert_eq!(axle_arena_finalizers_len(), 0);
    });
}

/// A destructor that allocates is served from the same arena: one chunk, a
/// non-null aligned pointer, and a later request does not alias it.
#[test]
fn test_finalizers_a_destructor_may_allocate_from_the_arena_being_run() {
    on_fresh_thread(|| {
        let _object = register_with(1, allocates_small);
        axle_arena_run_finalizers_to(0);
        let inside = ALLOCATED.with(Cell::get);
        assert!(!inside.is_null());
        assert_eq!(inside as usize % ALIGN, 0);
        assert_eq!(pool_counts().chunks, 1);
        let outside = axle_arena_allocate(FINALIZER_REQUEST);
        assert_ne!(outside, inside);
        axle_arena_free_all();
    });
}

/// A destructor may take an over-chunk block: it lands in `big_allocs`.
#[test]
fn test_finalizers_a_destructor_may_make_a_big_allocation() {
    on_fresh_thread(|| {
        let _object = register_with(1, allocates_big);
        axle_arena_run_finalizers_to(0);
        assert!(!ALLOCATED.with(Cell::get).is_null());
        assert_eq!(pool_counts().bigs, 1);
        axle_arena_free_all();
    });
}

/// During `free_all` the destructors run before any table is emptied: the
/// observer sees the chunk and the big still present (1, 0, 1).
#[test]
fn test_finalizers_free_all_runs_them_before_the_pool_is_released() {
    on_fresh_thread(|| {
        axle_arena_allocate(FINALIZER_REQUEST);
        axle_arena_allocate(CHUNK_SIZE + 1);
        let _object = register_with(1, observes_pool);
        axle_arena_free_all();
        assert_eq!(
            OBSERVED.with(Cell::get),
            Some(PoolCounts {
                chunks: 1,
                freelist: 0,
                bigs: 1
            })
        );
        assert_eq!(pool_counts().chunks, 0);
    });
}

/// An object living in arena memory is still readable when its destructor
/// runs before the rewind: tag 0x42 is logged, and only then does the rewind
/// park the chunk.
#[test]
fn test_finalizers_run_before_the_rewind_so_the_object_is_still_readable() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mark = arena.mark();
        let object = arena.alloc(16);
        // SAFETY: `object` addresses 16 live arena bytes.
        unsafe { *object = ARENA_TAG };
        axle_arena_push_finalizer(object, record);
        axle_arena_run_finalizers_to(0);
        arena.rewind(mark);
        assert_eq!(log(), vec![ARENA_TAG]);
        assert_eq!(pool_counts().freelist, 1);
        axle_arena_free_all();
    });
}

/// A rewind does not run finalizers by itself: the entry survives it (length
/// 1, log empty) until the run entry point is called.
#[test]
fn test_finalizers_a_rewind_alone_does_not_run_them() {
    on_fresh_thread(|| {
        let mut arena = InlineArena::new();
        let mark = arena.mark();
        arena.alloc(16);
        let _object = register(1);
        arena.rewind(mark);
        assert_eq!(axle_arena_finalizers_len(), 1);
        assert!(log().is_empty());
        axle_arena_run_finalizers_to(0);
        assert_eq!(log(), vec![1]);
        axle_arena_free_all();
    });
}

/// After a partial run the thread's shutdown takes the rest: [3] first, then
/// free_all adds 2, 1.
#[test]
fn test_finalizers_free_all_runs_the_remainder_after_a_partial_run() {
    on_fresh_thread(|| {
        let _objects: Vec<Box<u8>> = (1..=3).map(register).collect();
        axle_arena_run_finalizers_to(2);
        assert_eq!(log(), vec![3]);
        axle_arena_free_all();
        assert_eq!(log(), vec![3, 2, 1]);
        assert_eq!(axle_arena_finalizers_len(), 0);
    });
}

/// The thread-end teardown runs three registrations newest first and drains the
/// list; a second teardown finds nothing.
#[test]
fn test_finalizers_teardown_runs_everything_lifo_and_is_repeatable() {
    on_fresh_thread(|| {
        let _objects: Vec<Box<u8>> = (1..=3).map(register).collect();
        teardown();
        assert_eq!(log(), vec![3, 2, 1]);
        assert_eq!(axle_arena_finalizers_len(), 0);
        teardown();
        assert_eq!(log(), vec![3, 2, 1]);
    });
}

/// `free_all` with nothing registered is quiet.
#[test]
fn test_finalizers_free_all_with_no_registration_runs_nothing() {
    on_fresh_thread(|| {
        axle_arena_free_all();
        assert!(log().is_empty());
        assert_eq!(axle_arena_finalizers_len(), 0);
    });
}

/// A parked state is settled by `run_all_finalizers`: three entries run newest
/// first and the state's list is empty afterwards.
#[test]
fn test_finalizers_run_all_drains_a_parked_state_lifo() {
    on_fresh_thread(|| {
        let objects: Vec<Box<u8>> = (1..=3).map(Box::new).collect();
        let mut state = ArenaState::empty();
        for object in &objects {
            state
                .finalizers
                .push((&**object as *const u8 as *mut u8, record));
        }
        run_all_finalizers(&mut state);
        assert_eq!(log(), vec![3, 2, 1]);
        assert!(state.finalizers.is_empty());
    });
}
