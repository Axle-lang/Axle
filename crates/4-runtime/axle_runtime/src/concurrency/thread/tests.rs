//! The OS-thread pair end to end: spawn, join, the raise a join re-arms, and
//! the refusals a wrong or spent handle earns.

use core::ptr;
use core::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::spawn_args::{axle_spawn_args_alloc, axle_spawn_args_free};

extern "C" fn returns_42(_arg: *mut u8) -> i64 {
    42
}

extern "C" fn reads_i32_arg(arg: *mut u8) -> i64 {
    // Treat `arg` as a `*mut i32` and return its value widened.
    // Matches the codegen pattern for `spawn fn(i32)`.
    unsafe { (*(arg as *const i32)) as i64 }
}

#[test]
fn test_thread_spawn_successive_handles_increase() {
    unsafe {
        let h1 = axle_thread_spawn(returns_42, ptr::null_mut(), None);
        let h2 = axle_thread_spawn(returns_42, ptr::null_mut(), None);
        assert!(h2 > h1, "{} should be > {}", h2, h1);
        axle_thread_await(h1);
        axle_thread_await(h2);
    }
}

#[test]
fn test_thread_await_returns_the_body_value() {
    unsafe {
        let h = axle_thread_spawn(returns_42, ptr::null_mut(), None);
        assert_eq!(axle_thread_await(h), 42);
    }
}

#[test]
fn test_thread_spawn_arg_pointer_reaches_the_body() {
    unsafe {
        let buf = axle_spawn_args_alloc(4);
        *(buf as *mut i32) = 123;
        let h = axle_thread_spawn(reads_i32_arg, buf, None);
        let got = axle_thread_await(h);
        assert_eq!(got, 123);
        axle_spawn_args_free(buf, 4);
    }
}

#[test]
fn test_thread_spawn_many_concurrent_all_resolve() {
    unsafe {
        let handles: Vec<i64> = (0..32)
            .map(|_| axle_thread_spawn(returns_42, ptr::null_mut(), None))
            .collect();
        let mut sum = 0i64;
        for h in handles {
            sum += axle_thread_await(h);
        }
        assert_eq!(sum, 42 * 32);
    }
}

/// A handle nothing filed is refused loudly: the join raises rather than
/// answering a fabricated value, and the raise is taken here so it does not
/// outlive the test on this thread.
#[test]
fn test_thread_await_unknown_handle_raises_and_returns_zero() {
    // SAFETY: any `i64` is acceptable input; the slot poll is followed by the
    // take that clears it.
    unsafe {
        let bogus = i64::MAX - 1;
        assert_eq!(axle_thread_await(bogus), 0);
        assert!(
            crate::exception::axle_has_exception(),
            "an unknown handle must raise, not return a fabricated 0"
        );
        crate::exception::axle_take_exception();
    }
}

/// A lent task whose result a peer has posted reads as finished to a peek,
/// though no step has filed it yet: a loop that only asks `isAlive` runs no
/// step, and would see the task alive for ever.
#[test]
fn test_task_is_alive_reads_a_posted_completion_of_a_lent_task_as_finished() {
    use crate::handle_bind::{mint_handle, HandleOwner};
    use crate::inbox::Loan;
    use crate::result_drop::ResultDrop;
    use crate::task_table::TaskEntry;

    std::thread::spawn(|| {
        let handle = mint_handle(HandleOwner::current());
        with_tasks(|t| t.insert_plain(handle, TaskEntry::OnLoan))
            .expect("a live thread always has a task table");
        // SAFETY: any `i64` is acceptable input to the peek.
        assert!(
            unsafe { axle_task_is_alive(handle) },
            "a running loan is alive"
        );
        crate::inbox::current_inbox().post_loan(Loan {
            handle,
            result: 0,
            exception: None,
            result_drop: ResultDrop::None,
        });
        // SAFETY: as above.
        assert!(
            !unsafe { axle_task_is_alive(handle) },
            "a loan whose result is posted is not alive, filed or not"
        );
        crate::thread_teardown::run();
    })
    .join()
    .expect("the peeking thread");
}

/// Counts one call on the counter it is handed: the argument block of these tests.
extern "C" fn counts_a_reclaim(arg: *mut u8) {
    // SAFETY: every test below passes the address of a counter that outlives the call.
    let reclaimed = unsafe { &*(arg as *const AtomicUsize) };
    reclaimed.fetch_add(1, Ordering::SeqCst);
}

/// A created thread whose argument block is `reclaimed`.
fn created(reclaimed: &AtomicUsize) -> i64 {
    let arg = ptr::from_ref(reclaimed).cast_mut().cast::<u8>();
    // SAFETY: the body never reads its argument, and the counter outlives the handle.
    unsafe { axle_thread_create(returns_42, arg, Some(counts_a_reclaim)) }
}

fn has_a_row(handle: i64) -> bool {
    with_tasks(|tasks| tasks.contains_key(&handle)).unwrap_or_default()
}

#[test]
fn test_give_up_thread_never_started_reclaims_its_arguments_once() {
    let reclaimed = AtomicUsize::new(0);
    let handle = created(&reclaimed);
    give_up_thread(handle);
    give_up_thread(handle);
    assert_eq!(reclaimed.load(Ordering::SeqCst), 1);
}

#[test]
fn test_give_up_thread_never_started_leaves_the_other_threads_alone() {
    let (given_up, kept) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let first = created(&given_up);
    let second = created(&kept);
    give_up_thread(first);
    assert_eq!(kept.load(Ordering::SeqCst), 0);
    start_created_thread(second);
    assert_eq!(unsafe { axle_thread_await(second) }, 42);
}

#[test]
fn test_give_up_thread_with_no_argument_to_reclaim_does_nothing_else() {
    let handle = unsafe { axle_thread_create(returns_42, ptr::null_mut(), None) };
    give_up_thread(handle);
    assert!(!has_a_row(handle));
}

/// The thunk of a started thread frees its own arguments: giving the handle up must not.
#[test]
fn test_give_up_thread_started_forgets_the_row_and_reclaims_nothing() {
    let reclaimed = AtomicUsize::new(0);
    let handle = created(&reclaimed);
    start_created_thread(handle);
    assert!(has_a_row(handle));
    give_up_thread(handle);
    assert!(!has_a_row(handle));
    assert_eq!(reclaimed.load(Ordering::SeqCst), 0);
}

#[test]
fn test_give_up_thread_after_the_join_does_nothing() {
    let handle = unsafe { axle_thread_spawn(returns_42, ptr::null_mut(), None) };
    assert_eq!(unsafe { axle_thread_await(handle) }, 42);
    give_up_thread(handle);
    assert!(!has_a_row(handle));
}

#[test]
fn test_give_up_thread_of_a_handle_that_names_nothing_does_nothing() {
    for handle in [0, -1, i64::MAX] {
        give_up_thread(handle);
        assert!(!has_a_row(handle));
    }
}
