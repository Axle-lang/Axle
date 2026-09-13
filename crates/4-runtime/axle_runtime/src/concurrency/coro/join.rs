//! `Async::all` / `await all`'s consume-side collector — join a set of
//! `Future<T>` handles as a **suspending** state machine.
//!
//! The mint half (`axle_coro_create` with a codegen-synthesised "join
//! resume" function, see `axle_codegen::hir_codegen::concurrency::join_create`)
//! registers a real `Future<T[]>` handle — storable, passable, awaitable
//! later exactly like any other coroutine, since it rides the ordinary
//! `TaskEntry::Coro` path. This module supplies the runtime primitives that
//! synthesised resume function calls.
//!
//! ## Why a collector, not a blocking drive
//!
//! The join handle is itself a coroutine, resumed from *inside* the event
//! loop's resume batch. An earlier design drove every child to completion in
//! one blocking call (`run_one_round` / `park_idle` in a loop) from within
//! that resume — which **deadlocks**: the enclosing batch has already drained
//! the runnable queue and flagged every sibling child `running`, so the
//! re-entrant `run_one_round` finds nothing runnable and the children it is
//! waiting on can never advance. The join must instead **suspend** like any
//! other await and let the ordinary, un-nested top-level loop advance the
//! children.
//!
//! ## The three primitives
//!
//! - [`axle_join_begin`] mints the [`JoinState`] that persists across the
//!   join's suspensions (growing result buffer, child cursor, first-by-order
//!   exception).
//! - [`axle_join_step`] does one **non-driving** pass in array order:
//!   `try_consume` each not-yet-collected child, advancing over the ready
//!   ones; on the first still-pending child it records that child as the
//!   coroutine's park dependency and returns [`JOIN_STEP_PENDING`] so the
//!   join yields. Settling that child (by the top-level loop) wakes the join,
//!   which steps again from where it left off.
//! - [`axle_join_take_raw`] materialises the collected raw `i64` results and
//!   [`axle_join_finish`] reclaims the state (re-stashing the first exception
//!   on the throw path).
//!
//! ## Wait-for-all, raise-first
//!
//! Children are collected strictly in **array order**. The **first** child
//! (by array index, not settle time) that completes exceptionally, is
//! reported unknown, or is the wrong verb becomes the one exception
//! re-stashed once every child has settled; every other outcome is discarded.
//! No child is skipped: the cursor always reaches `count`.

use std::{mem, ptr};

use axle_common::abi::{JOIN_STEP_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW};
use axle_common::lang::exception_name as exception_class_name;

use super::consume;
use super::consume::{try_consume_raw, ConsumeRaw};
use crate::coro::{StashedException, PARK_DEP};
use crate::coro_scheduler::capture_pending;
use crate::{diag, marshal};

/// The join's cross-suspension state, heap-owned and reached by the
/// codegen-synthesised join-resume function through an opaque `*mut u8` it
/// parks in its frame. Minted by [`axle_join_begin`], reclaimed by
/// [`axle_join_finish`].
struct JoinState {
    /// The `count` child handles, in array order. Borrowed from the
    /// `JoinCreate`-owned futures buffer, which codegen keeps alive (in the
    /// join frame) until a terminal step and frees alongside this state.
    children: *const i64,
    count: usize,
    /// Index of the next child to collect — the cursor that lets a resume
    /// continue where the previous suspension left off.
    next: usize,
    /// Collected raw (unnarrowed) `i64` results, one per settled child, in
    /// array order. `results.len() == next`.
    results: Vec<i64>,
    /// `Some` once the first-by-array-order failure is known; later failures
    /// are discarded (only set while still `None`), preserving array order.
    first_exc: Option<StashedException>,
}

/// Allocate the [`JoinState`] for a join over `children[0..count)`. Called
/// once, on the join-resume function's first entry.
///
/// # Safety
///
/// `children` must point at `count` valid `i64` handles that stay live until
/// [`axle_join_finish`] runs. `count >= 0`.
#[no_mangle]
pub unsafe extern "C" fn axle_join_begin(children: *const i64, count: i64) -> *mut u8 {
    let n = count.max(0) as usize;
    let state = Box::new(JoinState {
        children,
        count: n,
        next: 0,
        results: Vec::with_capacity(n),
        first_exc: None,
    });
    Box::into_raw(state) as *mut u8
}

/// One non-driving collection pass. Advances the cursor over every currently
/// ready child in array order, returning [`JOIN_STEP_PENDING`] the moment a
/// child is not yet ready (having recorded it as this coroutine's park
/// dependency), or [`JOIN_STEP_DONE`] / [`JOIN_STEP_THREW`] once the cursor
/// reaches `count`.
///
/// # Safety
///
/// `js` must be a live [`JoinState`] pointer from [`axle_join_begin`] whose
/// `children` are still valid. Runs during the join coroutine's resume, so
/// `PARK_DEP` is read by the scheduler right after it returns.
#[no_mangle]
pub unsafe extern "C" fn axle_join_step(js: *mut u8) -> i64 {
    // SAFETY: `js` is the live `JoinState` box minted by `axle_join_begin`;
    // the caller (the join-resume function) holds it in its frame and does
    // not alias it — this is the sole `&mut` for the duration of the step.
    let state = unsafe { &mut *(js as *mut JoinState) };
    while state.next < state.count {
        // SAFETY: `children` is a valid `i64[count]`; `next < count`.
        let handle = unsafe { *state.children.add(state.next) };
        match try_consume_raw(handle) {
            ConsumeRaw::Value(v) => {
                state.results.push(v);
                state.next += 1;
            }
            ConsumeRaw::Exception(exc) => {
                if state.first_exc.is_none() {
                    state.first_exc = Some(exc);
                } else {
                    // Only the first-by-array-order failure is re-raised on
                    // `axle_join_finish`; every later child's exception is
                    // discarded here. Free its object so a non-first throw
                    // does not leak (the abandoned capture's sole owner).
                    // SAFETY: this capture is neither re-stashed nor caught.
                    unsafe { exc.discard() };
                }
                state.results.push(0);
                state.next += 1;
            }
            ConsumeRaw::Missing => {
                record_synthetic_failure(
                    state,
                    "Async::all: unknown or already-consumed future in the joined set",
                );
                state.next += 1;
            }
            ConsumeRaw::WrongVerb => {
                record_synthetic_failure(
                    state,
                    "Async::all: a Task<T> thread handle cannot be joined (use spawn/.join() instead)",
                );
                state.next += 1;
            }
            ConsumeRaw::Pending => {
                // Park the join on this child. The scheduler reads `PARK_DEP`
                // after this resume returns and registers the join as a waiter
                // on `handle`, so the un-nested top-level loop advances the
                // child and settling it re-queues the join for the next step.
                PARK_DEP.with(|d| d.set(handle));
                return JOIN_STEP_PENDING;
            }
        }
    }
    if state.first_exc.is_some() {
        JOIN_STEP_THREW
    } else {
        JOIN_STEP_DONE
    }
}

/// Raise `message` and fold the just-armed exception into `first_exc` (only if
/// it is the first failure), so the thread's exception slot stays *empty*
/// while later children are still collected — the same deferred-restash
/// contract the completed-exceptionally branch upholds. A `0` result stands in
/// for the failed slot.
fn record_synthetic_failure(state: &mut JoinState, message: &str) {
    marshal::raise(exception_class_name::ILLEGAL_STATE, message);
    match capture_pending() {
        Some(exc) if state.first_exc.is_none() => state.first_exc = Some(exc),
        // A later synthetic failure is discarded like a later real one. These
        // are native (placeholder) throws, so `discard` frees nothing — but it
        // keeps every "not the first failure" edge on one uniform contract.
        // SAFETY: this capture is neither re-stashed nor caught.
        Some(exc) => unsafe { exc.discard() },
        None => {}
    }
    state.results.push(0);
}

/// Materialise the collected raw results into a fresh header-bearing
/// `i64[count]` buffer (the same `[ capacity | length ]` layout as any dynamic
/// array). Called on [`JOIN_STEP_DONE`]; codegen narrows each element to `T`.
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`] whose cursor has
/// reached `count`.
#[no_mangle]
pub unsafe extern "C" fn axle_join_take_raw(js: *mut u8) -> *mut u8 {
    // SAFETY: live `JoinState` box; read-only here.
    let state = unsafe { &*(js as *const JoinState) };
    // SAFETY: `results.len() == count`; the header is written before any
    // element, matching every other dynamic-array producer's layout.
    unsafe { alloc_raw_i64_array(&state.results) }
}

/// Reclaim the [`JoinState`]. On the throw path (`threw != 0`) re-stash its
/// first-by-order exception onto this thread's slot first, immediately before
/// the join-resume's post-call poll inspects it (mirrors the single-await
/// path's restash).
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`], consumed here.
#[no_mangle]
pub unsafe extern "C" fn axle_join_finish(js: *mut u8, threw: i64) {
    // SAFETY: reclaim the box minted by `axle_join_begin`; called exactly once
    // per join on its terminal step.
    let state = unsafe { Box::from_raw(js as *mut JoinState) };
    if threw != 0 {
        if let Some(exc) = state.first_exc {
            // SAFETY: restash on the consuming thread, right before the
            // join-resume's `axle_has_exception` poll (the single-await
            // contract `restash_exception` already relies on).
            unsafe { consume::restash_exception(exc) };
        }
    }
    // `state` (and its `results` buffer) dropped here.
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
    use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE, ARRAY_LEN_OFFSET};
    let header = ARRAY_HEADER_SIZE as usize;
    // The cap / len words sit at `user_ptr + {CAP,LEN}_OFFSET`; measured from
    // the allocation base (`user_ptr - header`) that is `header + OFFSET` —
    // derived from the SSOT constants, never a hand-typed byte offset.
    let cap_off = (header as i64 + ARRAY_CAP_OFFSET) as usize;
    let len_off = (header as i64 + ARRAY_LEN_OFFSET) as usize;
    let data = mem::size_of_val(values);
    // `values` is an existing slice, so `data` cannot overflow `usize`; the
    // `checked_add` guards the header term defensively and refuses rather than
    // wrapping to an undersized allocation.
    let Some(total) = header.checked_add(data) else {
        // Returning null would hand codegen a pointer it dereferences
        // unconditionally; abort deterministically like `axle_spawn_args_alloc`.
        diag::abort_with_diag(format_args!(
            "Axle runtime: join result array size overflow ({header} + {data} bytes)"
        ))
    };
    // SAFETY: `libc::malloc` with a non-zero size; the header + data bytes
    // are fully initialised below before any reader can observe them.
    let base = unsafe { libc::malloc(total) as *mut u8 };
    if base.is_null() {
        diag::abort_with_diag(format_args!(
            "Axle runtime: join result array allocation failed ({total} bytes, OOM)"
        ))
    }
    // SAFETY: `base` is a fresh `total`-byte allocation; `cap`/`len` each
    // write one in-bounds `i64` word at their SSOT-derived offset, and the
    // data words follow at the user-visible pointer `base + header`.
    unsafe {
        let cap_ptr = base.add(cap_off) as *mut i64;
        let len_ptr = base.add(len_off) as *mut i64;
        *cap_ptr = values.len() as i64;
        *len_ptr = values.len() as i64;
        let user_ptr = base.add(header) as *mut i64;
        ptr::copy_nonoverlapping(values.as_ptr(), user_ptr, values.len());
        user_ptr as *mut u8
    }
}
