//! The OS-thread pair end to end: spawn, join, the raise a join re-arms, and
//! the refusals a wrong or spent handle earns.

use core::ptr;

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
    use crate::task::tcb::ResultRelease;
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
        crate::inbox::current_inbox().post_loan(Loan::Completed {
            handle,
            result: 0,
            exception: None,
            release: ResultRelease::NONE,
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
