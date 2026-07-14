//! `Async::all` / `await all`'s consume-side driver — join a set of
//! `Future<T>` handles.
//!
//! The mint half (`axle_coro_create` with a codegen-synthesised "join
//! resume" function, see `axle_codegen::hir_codegen::concurrency::join_create`)
//! registers a real `Future<T[]>` handle — storable, passable, awaitable
//! later exactly like any other coroutine, since it rides the ordinary
//! `TaskEntry::Coro` path. This module supplies the one new runtime
//! primitive that synthesised resume function calls: drive every child
//! handle to completion, collecting raw (unnarrowed) `i64` results into a
//! header-bearing buffer codegen then narrows per-element (it alone knows
//! the element type `T` — CONV-001).
//!
//! ## Wait-for-all, raise-first
//!
//! Children are driven strictly in **array order**. Each settles under the
//! same round-robin the single-await path drives (`run_one_round` /
//! `park_idle`), so every other child — and every unrelated coroutine —
//! keeps advancing while this handle's turn is pending; sequential
//! observation order is not sequential *execution*. The **first** child (by
//! array index, not settle time) that completes exceptionally, is
//! reported unknown, or is the wrong verb becomes the one exception
//! re-stashed once every child has settled; every other outcome — success
//! or failure — is discarded. No child is skipped: the outer loop always
//! runs to `count`, so a later child's coroutine still reaches a terminal
//! state (and its resources are released) even after an earlier one
//! decided the outcome.

use super::consume::{try_consume_raw, ConsumeRaw};
use crate::coro_round::run_one_round;
use crate::coro_scheduler::{capture_pending, park_idle};
use axle_common::lang::exception_name as exception_class_name;

/// Drive every handle in `children[0..count)` to completion and collect
/// their raw `i64` results into a fresh header-bearing `i64[count]` buffer
/// (the same `[ capacity | length ]` layout as any dynamic array — see
/// `axle_common::limits::ARRAY_HEADER_SIZE`). If any child settled
/// exceptionally (or was missing / the wrong verb), the first-by-array-order
/// failure is restashed into this thread's exception slot and the call
/// returns null; codegen's post-call poll (the same one every `await`
/// gets) then routes it to an enclosing `catch` or propagates it. The
/// caller (the synthesised join-resume function) owns `children` and frees
/// it; this function only reads it.
///
/// # Safety
///
/// `children` must point at `count` valid, not-yet-consumed `i64` handles
/// (each minted by `axle_coro_create` / `axle_timer_create` /
/// `crate::coro::register_io*` / `crate::thread::axle_thread_spawn`).
/// `count >= 0`.
#[no_mangle]
pub unsafe extern "C" fn axle_join_drive_and_collect(children: *const i64, count: i64) -> *mut u8 {
    let n = count.max(0) as usize;
    let mut results: Vec<i64> = Vec::with_capacity(n);
    // `Some(exc)` once the first-by-order failure is known; further
    // failures at a higher index are discarded (the exception is only
    // ever set while it is still `None`, preserving array order). Every
    // failure branch — completed-exceptionally, missing, wrong-verb —
    // lands its exception here as an owned `StashedException`, so the
    // thread's exception slot stays *empty* for the remaining driving
    // rounds. A synthesised `raise` (missing / wrong-verb) is snapshotted
    // out of the slot with `capture_pending` the instant it is armed; the
    // sole restash happens once, at the end, after every child settled.
    let mut first_exc: Option<crate::coro::StashedException> = None;

    for i in 0..n {
        // SAFETY: `children` is a valid `i64[count]` per the caller contract.
        let handle = unsafe { *children.add(i) };
        let value = loop {
            match try_consume_raw(handle) {
                ConsumeRaw::Value(v) => break v,
                ConsumeRaw::Exception(exc) => {
                    if first_exc.is_none() {
                        first_exc = Some(exc);
                    }
                    break 0;
                }
                ConsumeRaw::Missing => {
                    crate::marshal::raise(
                        exception_class_name::ILLEGAL_STATE,
                        "Async::all: unknown or already-consumed future in the joined set",
                    );
                    // Drain the just-armed slot into `first_exc` (only if it
                    // is the first failure) so no driving round below runs
                    // with an armed slot — the corruption CONV-001's
                    // "sema decides" cousin here is: the slot is a per-thread
                    // singleton, it must be clean while we drive others.
                    let captured = capture_pending();
                    if first_exc.is_none() {
                        first_exc = captured;
                    }
                    break 0;
                }
                ConsumeRaw::WrongVerb => {
                    crate::marshal::raise(
                        exception_class_name::ILLEGAL_STATE,
                        "Async::all: a Task<T> thread handle cannot be joined (use spawn/.join() instead)",
                    );
                    let captured = capture_pending();
                    if first_exc.is_none() {
                        first_exc = captured;
                    }
                    break 0;
                }
                ConsumeRaw::Pending => {
                    if !run_one_round() {
                        park_idle();
                    }
                }
            }
        };
        results.push(value);
    }

    if let Some(exc) = first_exc {
        // SAFETY: restashing on this thread, immediately before the
        // synthesised resume function's post-call-equivalent check polls it
        // (mirrors the single-await path's immediate restash).
        unsafe { super::consume::restash_exception(exc) };
        return std::ptr::null_mut();
    }
    // SAFETY: `results.len() == n`; the header is written before any
    // element, matching every other dynamic-array producer's layout.
    unsafe { alloc_raw_i64_array(&results) }
}

/// Allocate a header-bearing `i64[values.len()]` buffer
/// (`[ i64 capacity | i64 length ] [ i64 x capacity ]`, matching
/// `axle_common::limits::ARRAY_HEADER_SIZE` / `ARRAY_CAP_OFFSET` /
/// `ARRAY_LEN_OFFSET`) and copy `values` into it. Returns the user-visible
/// pointer (past the header) codegen's `array_len` / element GEP / bare
/// free already know how to read.
///
/// # Safety
///
/// None beyond ordinary allocation — `values` is read-only.
unsafe fn alloc_raw_i64_array(values: &[i64]) -> *mut u8 {
    let header = axle_common::limits::ARRAY_HEADER_SIZE as usize;
    let data = std::mem::size_of_val(values);
    let total = header + data;
    // SAFETY: `libc::malloc` with a non-zero size; the header + data bytes
    // are fully initialised below before any reader can observe them.
    let base = unsafe { libc::malloc(total) as *mut u8 };
    if base.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: `base` is a fresh `total`-byte allocation; `cap`/`len` each
    // write one in-bounds `i64` word, and the data words follow at the
    // user-visible pointer `base + header`.
    unsafe {
        let cap_ptr = base as *mut i64;
        let len_ptr = base.add(8) as *mut i64;
        *cap_ptr = values.len() as i64;
        *len_ptr = values.len() as i64;
        let user_ptr = base.add(header) as *mut i64;
        std::ptr::copy_nonoverlapping(values.as_ptr(), user_ptr, values.len());
        user_ptr as *mut u8
    }
}
