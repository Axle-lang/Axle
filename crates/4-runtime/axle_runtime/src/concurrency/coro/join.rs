//! `Async::all` / `await all`'s consume-side collector: a set of `Future<T>`
//! handles joined as a **suspending** state machine.
//!
//! The mint half (`axle_coro_create` with a codegen-synthesised join-resume
//! function, `axle_codegen::hir_codegen::concurrency::join_create`) registers an
//! ordinary `TaskEntry::Coro` `Future<T[]>`, storable and awaitable like any
//! other. This module supplies the primitives that resume function calls.
//!
//! ## Why a collector, not a blocking drive
//!
//! The join is resumed from inside the loop's resume batch, which has already
//! drained the runnable queue and flagged every sibling child `running`. A
//! blocking drive of its children from there would find nothing runnable and
//! deadlock, so the join suspends like any await and lets the un-nested
//! top-level loop advance the children.
//!
//! ## The collector owns the join
//!
//! [`JoinState`] owns the children buffer, the children not yet collected, the
//! results so far and the first-by-order exception, and its `Drop` releases
//! whatever is left. A `.timeout` that cancels the join mid-suspend releases all
//! of it through the frame's one descriptor entry ([`drop_join_state`]).
//!
//! ## The primitives
//!
//! - [`axle_join_begin`] mints the collector from the children buffer and the
//!   element's release kind.
//! - [`axle_join_step`] makes one **non-driving** pass in array order. On the
//!   first still-pending child it records that child as the park dependency and
//!   returns [`JOIN_STEP_PENDING`]; settling it wakes the join, which resumes
//!   from the cursor.
//! - [`axle_join_count`] and [`axle_join_results`] expose the raw `i64` results
//!   in place for codegen to narrow; the collector keeps the buffer.
//!   [`axle_join_finish`] reclaims the collector, re-stashing the first exception.
//!
//! ## Wait-for-all, raise-first
//!
//! Children are collected strictly in **array order**, and none is skipped. The
//! first child by index (not settle time) that raises, is unknown or is the
//! wrong verb becomes the one exception re-stashed once every child has
//! settled; every other outcome is discarded and the other children's values
//! are released with it.

use core::{mem, ptr};

use axle_common::abi::{JOIN_STEP_DONE, JOIN_STEP_PENDING, JOIN_STEP_THREW};
use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_HEADER_SIZE};

use super::consume::{axle_coro_cancel, try_consume_raw, ConsumeRaw};
use crate::coro::types::ResultDrop;
use crate::coro::{StashedException, PARK_DEP};
use crate::coro_scheduler::capture_pending;
use crate::refusal::{self, Door, Refusal};
use crate::{diag, module_release};

/// The join's cross-suspension state, reached by the join-resume function
/// through an opaque `*mut u8` its frame holds. Minted by [`axle_join_begin`],
/// reclaimed by [`axle_join_finish`] on a terminal step or [`drop_join_state`]
/// on a cancel.
struct JoinState {
    /// The user pointer of the `Future<T>[]` buffer the join took: `count`
    /// child handles in array order, freed with the state.
    children: *mut u8,
    count: usize,
    /// Index of the next child to collect.
    next: usize,
    /// Raw `i64` results, one per settled child in array order
    /// (`results.len() == next`); a failed child's slot holds `0`.
    results: Vec<i64>,
    /// Who releases the values in `results`; the buffer itself is always the
    /// collector's.
    results_owner: ResultsOwner,
    /// How a discarded result is released: sema's `HirJoinCreate::elem_drop`,
    /// decoded as a value release only.
    elem_drop: ResultDrop,
    /// The first-by-array-order failure; later ones are discarded.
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
    /// Release what the join still owns: the children buffer, the values the
    /// other children produced on the throw path, and, on a cancel, every
    /// uncollected child and the exception nobody will catch.
    ///
    /// A child is cancelled only as far as `axle_coro_cancel` can: a stackful
    /// or loaned child runs on and releases its own outcome, and a thread child
    /// is left as it is.
    fn drop(&mut self) {
        for index in self.next..self.count {
            // SAFETY: a handle this join owns and never consumed; no child is
            // being resumed while its join is torn down.
            unsafe { axle_coro_cancel(self.child(index)) };
        }
        if matches!(self.results_owner, ResultsOwner::Collector) {
            for &value in &self.results {
                // SAFETY: a settled child's result the collector still owns
                // (`axle_join_results` flips the owner); a failed child's `0`
                // is released as null, which every `ResultDrop` tolerates.
                unsafe { self.elem_drop.release(value) };
            }
        }
        if let Some(exc) = self.first_exc.take() {
            // SAFETY: neither re-stashed nor caught; `axle_join_finish` takes
            // it first on the throw path.
            unsafe { exc.discard() };
        }
        // SAFETY: the buffer was handed to the join at its creation and nothing
        // else releases it.
        unsafe { free_handle_array(self.children) };
    }
}

/// Mint the [`JoinState`] for a join over the `count` handles of `children`.
/// `elem_kind` / `elem_dtor` are the element type's release pair, as
/// `axle_coro_create` receives for a result.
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

/// One non-driving collection pass over the ready children in array order:
/// [`JOIN_STEP_PENDING`] at the first one not ready (recorded as the park
/// dependency), else [`JOIN_STEP_DONE`] / [`JOIN_STEP_THREW`] at `count`.
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`]. It runs during
/// the join's resume, so the scheduler reads `PARK_DEP` right after.
#[no_mangle]
pub unsafe extern "C" fn axle_join_step(js: *mut u8) -> i64 {
    // SAFETY: the live box from `axle_join_begin`, held unaliased in the join
    // frame: the sole `&mut` for the step.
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
                    // Only the first failure is re-raised; a later capture is
                    // freed here or it leaks.
                    // SAFETY: neither re-stashed nor caught.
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
                // The scheduler parks the join on `handle` after this resume.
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

/// Raise `reason` under `await all` and fold the armed exception into
/// `first_exc` if it is the first failure, so the thread's slot stays empty
/// while later children are collected. A `0` result stands in for the slot.
fn record_synthetic_failure(state: &mut JoinState, reason: Refusal) {
    refusal::raise(Door::AwaitAll, reason);
    match capture_pending() {
        Some(exc) if state.first_exc.is_none() => state.first_exc = Some(exc),
        // Native throws free nothing on discard; the call keeps every
        // "not the first failure" edge on one contract.
        // SAFETY: neither re-stashed nor caught.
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
/// Called on [`JOIN_STEP_DONE`]. Codegen narrows each element into the array it
/// builds, which owns the values from here, so the collector stops releasing
/// them. The pointer is valid until [`axle_join_finish`].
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

/// Reclaim the [`JoinState`], re-stashing its first-by-order exception just
/// before the join-resume's post-call poll, so whether the join threw is
/// decided once, by the collector.
///
/// # Safety
///
/// `js` must be a live [`JoinState`] from [`axle_join_begin`], consumed here.
#[no_mangle]
pub unsafe extern "C" fn axle_join_finish(js: *mut u8) {
    // SAFETY: the box from `axle_join_begin`, reclaimed once on the terminal step.
    let mut state = unsafe { Box::from_raw(js as *mut JoinState) };
    if let Some(exc) = state.first_exc.take() {
        // SAFETY: restashed on the consuming thread before its exception poll.
        unsafe { exc.restash() };
    }
}

/// Reclaim a [`JoinState`] cancelled before a terminal step (the frame
/// teardown's `SlotDrop::JoinCollector`). Nothing is re-stashed: no one awaits
/// a cancelled join.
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
/// makes. The bytes go to the huge tier's deallocator, through
/// [`module_release::release_module_array`], because the buffer's tier is a
/// run-time fact: `munmap` for a huge one, `libc::free` for a small one.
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
        module_release::release_module_array(base as *mut libc::c_void, total as usize);
    }
}
