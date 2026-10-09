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
//! loop's resume batch. A blocking drive of its children from within that
//! resume **deadlocks**: the enclosing batch has already drained the runnable
//! queue and flagged every sibling child `running`, so a re-entrant
//! `run_one_round` finds nothing runnable and the children it waits on never
//! advance. The join therefore **suspends** like any other await and lets the
//! un-nested top-level loop advance the children.
//!
//! ## The collector owns the join
//!
//! [`JoinState`] owns everything the join holds between its creation and its
//! terminal step — the `Future<T>[]` children buffer, the children not yet
//! collected, the element results collected so far and the first-by-order
//! exception — and its `Drop` releases whatever is still there. So the join
//! frame owns one payload, the collector, and a `.timeout` that cancels the
//! join mid-suspend releases all of it through the frame's one descriptor
//! entry ([`drop_join_state`]).
//!
//! ## The primitives
//!
//! - [`axle_join_begin`] mints the collector at the join's creation, taking
//!   the children buffer and the element's release kind.
//! - [`axle_join_step`] does one **non-driving** pass in array order:
//!   `try_consume` each not-yet-collected child, advancing over the ready
//!   ones; on the first still-pending child it records that child as the
//!   coroutine's park dependency and returns [`JOIN_STEP_PENDING`] so the
//!   join yields. Settling that child (by the top-level loop) wakes the join,
//!   which steps again from where it left off.
//! - [`axle_join_count`] and [`axle_join_results`] expose the collected raw
//!   `i64` results, in place, for codegen to narrow into the array it builds.
//!   The collector keeps owning that buffer; asking for the results only hands
//!   the *values* on. [`axle_join_finish`] reclaims the collector, re-stashing
//!   the first exception if one is held.
//!
//! ## Wait-for-all, raise-first
//!
//! Children are collected strictly in **array order**. The **first** child
//! (by array index, not settle time) that completes exceptionally, is
//! reported unknown, or is the wrong verb becomes the one exception
//! re-stashed once every child has settled; every other outcome is discarded,
//! and the values the other children produced are released with it.
//! No child is skipped: the cursor always reaches `count`.

use std::{mem, ptr};

use axle_common::abi::{JOIN_STEP_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW};
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE};

use super::consume::{axle_coro_cancel, try_consume_raw, ConsumeRaw};
use crate::coro::types::ResultDrop;
use crate::coro::{StashedException, PARK_DEP};
use crate::coro_scheduler::capture_pending;
use crate::refusal::{self, Door, Refusal};
use crate::{diag, memory};

/// The join's cross-suspension state, heap-owned and reached by the
/// codegen-synthesised join-resume function through an opaque `*mut u8` its
/// frame holds. Minted by [`axle_join_begin`], reclaimed by
/// [`axle_join_finish`] on a terminal step or [`drop_join_state`] on a cancel.
struct JoinState {
    /// The user pointer of the `Future<T>[]` buffer the join took from its
    /// creator — `count` child handles in array order, freed with the state.
    children: *mut u8,
    count: usize,
    /// Index of the next child to collect — the cursor that lets a resume
    /// continue where the previous suspension left off.
    next: usize,
    /// Collected raw (unnarrowed) `i64` results, one per settled child, in
    /// array order: `results.len() == next`. A failed child's slot holds `0`.
    results: Vec<i64>,
    /// Who releases the values in `results`; the buffer itself is always the
    /// collector's.
    results_owner: ResultsOwner,
    /// How one collected result is released when the join discards it — the
    /// element type's kind, sema's `HirJoinCreate::elem_drop`. Decoded as a value
    /// release only, so the collector kind reads as nothing to release.
    elem_drop: ResultDrop,
    /// `Some` once the first-by-array-order failure is known; later failures
    /// are discarded (only set while still `None`), preserving array order.
    first_exc: Option<StashedException>,
}

/// Who releases the values a [`JoinState`] collected.
enum ResultsOwner {
    /// The collector: a join that ends without handing its results on drops
    /// them with it.
    Collector,
    /// The array codegen narrowed them into, once [`axle_join_results`] ran.
    Array,
}

impl JoinState {
    /// The child handle at `index`.
    fn child(&self, index: usize) -> i64 {
        // SAFETY: `children` is the live `i64[count]` buffer the join owns and
        // every caller passes `index < count`.
        unsafe { *(self.children as *const i64).add(index) }
    }
}

impl Drop for JoinState {
    /// Release what the join still owns. On a terminal step that is the
    /// children buffer and, on the throw path, the values the other children
    /// produced; on a cancel it is also every child not yet collected and the
    /// stashed exception nobody will catch.
    ///
    /// Cancelling a child releases only what `axle_coro_cancel` can: a stackful
    /// or loaned child runs on and its outcome is released when it finishes,
    /// and a thread child is left as it is.
    fn drop(&mut self) {
        for index in self.next..self.count {
            // SAFETY: the child is a handle this join owns and never consumed,
            // and no child is the coroutine being resumed while its join is
            // torn down.
            unsafe { axle_coro_cancel(self.child(index)) };
        }
        if matches!(self.results_owner, ResultsOwner::Collector) {
            for &value in &self.results {
                // SAFETY: each value is a settled child's result the collector
                // still owns — `axle_join_results` flips the owner when it
                // hands them on. A failed child's slot is a `0` placeholder,
                // released as null, which every `ResultDrop` primitive
                // tolerates.
                unsafe { self.elem_drop.release(value) };
            }
        }
        if let Some(exc) = self.first_exc.take() {
            // SAFETY: a capture still here was neither re-stashed nor caught —
            // `axle_join_finish` takes it first on the throw path.
            unsafe { exc.discard() };
        }
        // SAFETY: the buffer was handed to the join at its creation and nothing
        // else releases it.
        unsafe { free_handle_array(self.children) };
    }
}

/// Mint the [`JoinState`] for a join over the `count` handles of `children`,
/// at the join's creation.
///
/// `elem_kind` / `elem_dtor` are the element type's release pair, the shape
/// `axle_coro_create` receives for a coroutine's result.
///
/// # Safety
///
/// `children` must be the user pointer of a live header-bearing `Future<T>[]`
/// buffer holding `count` handles, whose ownership passes to the join here.
#[no_mangle]
pub unsafe extern "C" fn axle_join_begin(
    children: *mut u8,
    count: i64,
    elem_kind: i64,
    elem_dtor: Option<extern "C" fn(*mut u8)>,
) -> *mut u8 {
    let n = count.max(0) as usize;
    let state = Box::new(JoinState {
        children,
        count: n,
        next: 0,
        results: Vec::with_capacity(n),
        results_owner: ResultsOwner::Collector,
        elem_drop: ResultDrop::from_abi(elem_kind, elem_dtor),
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
/// `js` must be a live [`JoinState`] pointer from [`axle_join_begin`]. Runs
/// during the join coroutine's resume, so `PARK_DEP` is read by the scheduler
/// right after it returns.
#[no_mangle]
pub unsafe extern "C" fn axle_join_step(js: *mut u8) -> i64 {
    // SAFETY: `js` is the live `JoinState` box minted by `axle_join_begin`;
    // the caller (the join-resume function) holds it in its frame and does
    // not alias it — this is the sole `&mut` for the duration of the step.
    let state = unsafe { &mut *(js as *mut JoinState) };
    while state.next < state.count {
        let handle = state.child(state.next);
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
                    // `axle_join_finish`; a later child's exception is freed
                    // here (the abandoned capture's sole owner) or it leaks.
                    // SAFETY: this capture is neither re-stashed nor caught.
                    unsafe { exc.discard() };
                }
                state.results.push(0);
                state.next += 1;
            }
            ConsumeRaw::Missing => {
                record_synthetic_failure(state, Refusal::UnknownHandle);
                state.next += 1;
            }
            ConsumeRaw::WrongVerb => {
                record_synthetic_failure(state, Refusal::ThreadHandle);
                state.next += 1;
            }
            ConsumeRaw::OwnHandle => {
                record_synthetic_failure(state, Refusal::OwnHandle);
                state.next += 1;
            }
            ConsumeRaw::Pending => {
                // The scheduler reads `PARK_DEP` after this resume and parks
                // the join on `handle`; settling the child re-queues it.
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

/// Raise `reason` under `await all` and fold the just-armed exception into
/// `first_exc` (only if it is the first failure), so the thread's exception
/// slot stays *empty* while later children are still collected — the same
/// deferred-restash contract the completed-exceptionally branch upholds. A `0`
/// result stands in for the failed slot.
fn record_synthetic_failure(state: &mut JoinState, reason: Refusal) {
    refusal::raise(Door::AwaitAll, reason);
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

/// How many results [`axle_join_results`] exposes — one per child.
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`] whose cursor has
/// reached `count`.
#[no_mangle]
pub unsafe extern "C" fn axle_join_count(js: *mut u8) -> i64 {
    // SAFETY: live `JoinState` box, and the join-resume function holds no other
    // reference to it during this call.
    let state = unsafe { &*(js as *const JoinState) };
    state.results.len() as i64
}

/// The collected raw results, [`axle_join_count`] of them, read in place.
///
/// Called on [`JOIN_STEP_DONE`]. Codegen narrows each element to `T` into the
/// array it builds, and that array owns the values from here, so the collector
/// stops releasing them. The buffer stays the collector's and dies with it: the
/// pointer is valid until [`axle_join_finish`].
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`] whose cursor has
/// reached `count`.
#[no_mangle]
pub unsafe extern "C" fn axle_join_results(js: *mut u8) -> *const i64 {
    // SAFETY: live `JoinState` box, and the join-resume function holds no other
    // reference to it during this call.
    let state = unsafe { &mut *(js as *mut JoinState) };
    state.results_owner = ResultsOwner::Array;
    state.results.as_ptr()
}

/// Reclaim the [`JoinState`]. A first-by-order exception it still holds is
/// re-stashed onto this thread's slot first, immediately before the
/// join-resume's post-call poll inspects it (mirrors the single-await path's
/// restash) — so whether the join threw is decided once, by the collector.
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`], consumed here.
#[no_mangle]
pub unsafe extern "C" fn axle_join_finish(js: *mut u8) {
    // SAFETY: reclaim the box minted by `axle_join_begin`; called exactly once
    // per join on its terminal step.
    let mut state = unsafe { Box::from_raw(js as *mut JoinState) };
    if let Some(exc) = state.first_exc.take() {
        // SAFETY: restash on the consuming thread, right before the
        // join-resume's `axle_has_exception` poll (the single-await contract).
        unsafe { exc.restash() };
    }
}

/// Reclaim a [`JoinState`] whose join was cancelled before a terminal step —
/// the frame teardown's `SlotDrop::JoinCollector` kind. The collector's `Drop`
/// releases what it owns; nothing is re-stashed, since no one awaits a
/// cancelled join.
///
/// # Safety
///
/// `p` is null or a live `*mut JoinState` from [`axle_join_begin`], released
/// exactly once here.
pub(crate) unsafe fn drop_join_state(p: *mut u8) {
    if !p.is_null() {
        // SAFETY: the box minted by `axle_join_begin`, consumed once here.
        drop(unsafe { Box::from_raw(p as *mut JoinState) });
    }
}

/// Release the `Future<T>[]` children buffer a join owns, from its user
/// pointer.
///
/// The byte size, `header + capacity * 8`, is read back out of the buffer's own
/// header — the `CountBound::HeaderRoundTrip` argument the dynamic-array free
/// makes. The bytes go to [`memory::__axle_runtime_huge_free`] because the
/// buffer's tier is a run-time fact: `munmap` for a huge one, `libc::free` for
/// a small one.
///
/// # Safety
///
/// `user_ptr` is null or the user pointer of a live header-bearing
/// `Future<T>[]` buffer, released exactly once here.
unsafe fn free_handle_array(user_ptr: *mut u8) {
    if user_ptr.is_null() {
        return;
    }
    // SAFETY: a live header-bearing buffer, so the capacity word
    // `ARRAY_CAP_OFFSET` behind the user pointer is inside the allocation.
    let cap =
        unsafe { ptr::read_unaligned(user_ptr.offset(ARRAY_CAP_OFFSET as isize) as *const i64) };
    let Ok(cap) = u64::try_from(cap) else {
        // A corrupted header: abort rather than hand `munmap` a wrapped length.
        diag::abort_with_diag(format_args!(
            "join children buffer has a negative capacity header"
        ))
    };
    let Some(total) = cap
        .checked_mul(mem::size_of::<i64>() as u64)
        .and_then(|data| data.checked_add(ARRAY_HEADER_SIZE))
    else {
        diag::abort_with_diag(format_args!("join children buffer size overflow"))
    };
    // SAFETY: `ARRAY_HEADER_SIZE == -ARRAY_CAP_OFFSET` (pinned by a `const _`
    // assert in `axle_common::limits`), so the capacity slot *is* the
    // allocation base; `total` is the exact byte count the paired allocation
    // requested. The dispatcher munmaps a huge buffer and libc-frees a small
    // one.
    unsafe {
        let base = user_ptr.offset(-(ARRAY_HEADER_SIZE as isize));
        memory::__axle_runtime_huge_free(base as *mut libc::c_void, total as usize);
    }
}
