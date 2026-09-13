//! `Async` — the static facade over the async (coroutine) world.
//!
//! `Async.sleep(ms)` mints a `Future<void>` timer on the event loop;
//! `await`ing it parks the coroutine cooperatively. The handle is the
//! runtime's `axle_timer_create` id, returned as the `Future`'s `i64`.
//! `Async` is a facade class, so the method is dispatched with a
//! (stateless) receiver — `_self` is the leading argument, unused.

use axle_runtime::coro;
use axle_stdlib_macros::axle_native;

/// `Async.sleep(ms) : Future<void>` — register a timer future resolving
/// after `ms` milliseconds and return its handle.
#[axle_native]
fn __axle_stdlib_concurrent_Async_sleep(_self: i64, ms: i64) -> i64 {
    // SAFETY: `axle_timer_create` reads no memory and has no
    // preconditions (`ms <= 0` resolves immediately); it only inserts a
    // timer entry into the thread-shared task table.
    unsafe { coro::axle_timer_create(ms) }
}
