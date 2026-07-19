//! The async task registry + its scheduling indices, behind one lock.
//!
//! The event loop must answer three questions every round — *which
//! coroutines are runnable*, *which IO futures need attempting*, *when is
//! the nearest timer*. A server built on awaited recursion holds many
//! suspended machines at once, so each answer must cost O(active), not
//! O(total registered handles). [`TaskTable`] keeps the `HashMap` plus a
//! secondary index per question so none of them scans the whole table.
//!
//! ## Safety model — over-complete, validated on use
//!
//! Every index is allowed to hold **stale** entries (a handle already
//! removed, a coroutine no longer runnable): the consumer re-checks the
//! map and skips anything that no longer matches, so a stale entry only
//! costs a wasted check, never a crash or a wrong resume. What the indices
//! must never do is **miss** a live entry — a runnable coroutine absent
//! from `runnable`, or a pending IO absent from `io_ids`, would hang. So
//! the maintenance rule is one-directional: *push on every transition that
//! could make something live; never rely on precise removal.* This makes
//! the structure robust against the drift that a precise dual-bookkeeping
//! scheme would risk.
//!
//! Reads (`get`, `len`, `iter`, …) go through `Deref` to the inner map so
//! call sites are unchanged; only the mutating + draining operations are
//! methods, which is the one place the indices are kept in step.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Deref;
use std::thread::JoinHandle;
use std::time::Instant;

/// What a spawned worker thread hands back: its widened `i64` result and any
/// exception it raised, captured on the worker (before its thread-local slot
/// dies) so the joiner can re-stash it. `None` on the normal-return path.
pub(crate) type ThreadOutcome = (i64, Option<crate::coro::StashedException>);

/// One registered task — the entry kind decides which consumption verb is
/// legal: a thread handle is `join`ed ([`crate::thread::axle_thread_await`]),
/// a coroutine handle is `await`ed ([`crate::coro::axle_coro_await`]). Both
/// worlds share the same handle space so an `i64` handle is globally
/// unambiguous.
pub(crate) enum TaskEntry {
    /// OS thread launched by [`crate::thread::axle_thread_spawn`]. The worker
    /// returns its widened result paired with any exception it raised: a throw
    /// arms the worker's thread-local exception slot and returns normally (the
    /// polling model), but that slot dies with the thread — so the worker
    /// captures the raise into a `Send` [`crate::coro::StashedException`] that
    /// [`crate::thread::axle_thread_await`] re-stashes on the joiner, mirroring
    /// the coroutine `Done` path.
    Thread(JoinHandle<ThreadOutcome>),
    /// Live coroutine registered by [`crate::coro::axle_coro_create`],
    /// advanced by the event loop.
    Coro(crate::coro::CoroTask),
    /// Finished coroutine awaiting consumption: result (or captured exception)
    /// parked until its awaiter takes it.
    Done {
        result: i64,
        exception: Option<crate::coro::StashedException>,
        /// How `result` must be released — see
        /// [`crate::coro::types::ResultDrop`]. `axle_future_cancel` releases
        /// it; a normal `await` consumes it instead. `ResultDrop::None` on
        /// the exception path (no result) and on every kind not yet
        /// classified this way.
        result_drop: crate::coro::types::ResultDrop,
    },
    /// Timer future from [`crate::coro::axle_timer_create`] — resolves once
    /// the deadline passes; the event loop parks until the nearest one when
    /// idle.
    Timer { deadline: Instant },
    /// Readiness-driven IO future (non-blocking socket op). The event loop
    /// attempts it every round and `poll(2)`s its fd while parked. Built by
    /// the stdlib's async natives through [`crate::coro::register_io`].
    Io(Box<dyn crate::coro::IoPollable>),
    /// Blocking work offloaded onto the runtime's bounded worker pool (file
    /// reads, DNS, HTTP — the libuv-style pool side). Unlike a user
    /// [`TaskEntry::Thread`], it is consumed with `await`, and an error
    /// outcome is raised on the consuming thread. The slot is shared with the
    /// pool worker that eventually publishes the job's `OffloadOutcome` into
    /// it — see [`crate::coro::OffloadSlot`] and
    /// [`crate::coro::register_offload`].
    Offload(std::sync::Arc<crate::coro::OffloadSlot>),
}

/// FxHash-style hasher for the `i64` future handles. The handles are a
/// dense monotonic counter, so the default SipHash is pure overhead on a
/// table touched on every future register / poll / consume; a single
/// multiply-rotate is collision-free enough and an order of magnitude
/// cheaper. Keyed only by `i64`/`u64` writes (the handle); the byte
/// fallback exists only to satisfy the trait.
#[derive(Default)]
pub(crate) struct FxI64Hasher(u64);

impl Hasher for FxI64Hasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write_u64(&mut self, i: u64) {
        const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(K);
    }
    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
}

type FxBuildHasher = BuildHasherDefault<FxI64Hasher>;
type TaskMap = HashMap<i64, TaskEntry, FxBuildHasher>;

/// One coroutine drained for resumption: its resume fn + the frame teardown
/// data (size + owned-string descriptor) the scheduler needs once the
/// machine completes or throws, without a second table lookup.
pub(crate) struct RunnableCoro {
    pub(crate) id: i64,
    pub(crate) resume: extern "C" fn(*mut u8) -> i64,
    pub(crate) frame: *mut u8,
    pub(crate) frame_size: i64,
    pub(crate) owned_str_offsets: *const i64,
    pub(crate) owned_str_count: i64,
    /// Carried so the scheduler can stamp it on the completed `Done` entry
    /// (see [`crate::coro::types::ResultDrop`]).
    pub(crate) result_drop: crate::coro::types::ResultDrop,
}

#[derive(Default)]
pub(crate) struct TaskTable {
    map: TaskMap,
    /// Coroutine handles that may be ready to resume. Over-complete:
    /// `take_runnable_tasks` validates each against the map.
    runnable: VecDeque<i64>,
    /// Handles inserted as `Io`. Over-complete: an entry that has since
    /// transitioned or been consumed lingers until `drain_io` filters it.
    io_ids: Vec<i64>,
    /// Pending timer deadlines → the handles waiting on them. Over-complete
    /// (a consumed timer's deadline may linger → at worst one early poll
    /// wake-up). Sorted, so the nearest is `keys().next()`.
    timers: BTreeMap<Instant, Vec<i64>>,
    /// Reverse dependency edge: `blocker handle → coroutines parked on it`.
    /// Drained back to `runnable` when the blocker resolves or vanishes.
    waiters: HashMap<i64, Vec<i64>, FxBuildHasher>,
}

impl Deref for TaskTable {
    type Target = TaskMap;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl TaskTable {
    /// `&mut TaskEntry` for an existing handle — callers that flip the
    /// `running` flag in place. Adding a *new* entry must use a typed
    /// `insert_*` so the indices stay complete.
    pub(crate) fn get_mut(&mut self, handle: &i64) -> Option<&mut TaskEntry> {
        self.map.get_mut(handle)
    }

    /// Register a fresh, runnable coroutine.
    pub(crate) fn insert_coro(&mut self, handle: i64, task: crate::coro::CoroTask) {
        self.map.insert(handle, TaskEntry::Coro(task));
        self.runnable.push_back(handle);
    }

    /// Register a pending IO future.
    pub(crate) fn insert_io(&mut self, handle: i64, io: Box<dyn crate::coro::IoPollable>) {
        self.map.insert(handle, TaskEntry::Io(io));
        self.io_ids.push(handle);
    }

    /// Register a timer future awaited at `deadline`.
    pub(crate) fn insert_timer(&mut self, handle: i64, deadline: Instant) {
        self.map.insert(handle, TaskEntry::Timer { deadline });
        self.timers.entry(deadline).or_default().push(handle);
    }

    /// Register an entry with no scheduling index (OS thread / offload —
    /// driven by `is_finished`, not the loop's rounds).
    pub(crate) fn insert_plain(&mut self, handle: i64, entry: TaskEntry) {
        self.map.insert(handle, entry);
    }

    /// Insert the outcome of an IO attempt: a finished op becomes `Done`
    /// (waking its waiters), an unfinished one re-registers as pending
    /// `Io`. The single reinsert path for `advance_io_round` and the eager
    /// fast path.
    pub(crate) fn insert_settled(&mut self, handle: i64, entry: TaskEntry) {
        match entry {
            TaskEntry::Io(io) => self.insert_io(handle, io),
            done => {
                self.map.insert(handle, done);
                self.wake_waiters(handle);
            }
        }
    }

    /// Replace `handle` with a completed `Done`, waking every coroutine
    /// parked on it.
    pub(crate) fn insert_done(
        &mut self,
        handle: i64,
        result: i64,
        exception: Option<crate::coro::StashedException>,
        result_drop: crate::coro::types::ResultDrop,
    ) {
        self.map.insert(
            handle,
            TaskEntry::Done {
                result,
                exception,
                result_drop,
            },
        );
        self.wake_waiters(handle);
    }

    /// Remove `handle` (consumed / cancelled), waking anything parked on it
    /// so a vanished blocker can never strand a waiter.
    pub(crate) fn remove(&mut self, handle: &i64) -> Option<TaskEntry> {
        let entry = self.map.remove(handle);
        self.wake_waiters(*handle);
        entry
    }

    /// Park coroutine `coro` on dependency `dep`. A `Coro`/`Io` dep parks
    /// it (recorded as a waiter, skipped until the dep resolves); a
    /// passively-ready dep (timer / thread / offload — no mutation marks it
    /// done) keeps it runnable so it re-checks each round. Returns the
    /// `blocked_on` to stamp on the `CoroTask`.
    pub(crate) fn park(&mut self, coro: i64, dep: i64) -> Option<i64> {
        match self.map.get(&dep) {
            Some(TaskEntry::Coro(_)) | Some(TaskEntry::Io(_)) => {
                self.waiters.entry(dep).or_default().push(coro);
                Some(dep)
            }
            // Passive or already-resolved dependency: stay runnable.
            _ => {
                self.runnable.push_back(coro);
                None
            }
        }
    }

    /// A coroutine that advanced its state but did not finish is runnable
    /// again (to reach its next suspension point).
    pub(crate) fn mark_runnable(&mut self, coro: i64) {
        self.runnable.push_back(coro);
    }

    fn wake_waiters(&mut self, handle: i64) {
        if let Some(waiters) = self.waiters.remove(&handle) {
            self.runnable.extend(waiters);
        }
    }

    /// Drain the runnable coroutines under the caller's single lock hold,
    /// marking each `running = true` in place and returning one
    /// [`RunnableCoro`] each. One pass: a stale id (already consumed, or a
    /// non-`Coro` / already-running entry the over-complete queue may carry)
    /// is skipped.
    pub(crate) fn take_runnable_tasks(&mut self) -> Vec<RunnableCoro> {
        let ids: Vec<i64> = self.runnable.drain(..).collect();
        ids.into_iter()
            .filter_map(|id| match self.map.get_mut(&id) {
                Some(TaskEntry::Coro(c)) if !c.running => {
                    c.running = true;
                    Some(RunnableCoro {
                        id,
                        resume: c.resume,
                        frame: c.frame,
                        frame_size: c.frame_size,
                        owned_str_offsets: c.owned_str_offsets,
                        owned_str_count: c.owned_str_count,
                        result_drop: c.result_drop,
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// Drain the pending IO handles, removing each from the map for its
    /// lock-free attempt. Stale ids (already gone) are skipped. Pending
    /// ones are re-registered by the caller via [`insert_settled`] in a
    /// single subsequent lock acquisition.
    pub(crate) fn drain_io(&mut self) -> Vec<(i64, Box<dyn crate::coro::IoPollable>)> {
        // Single-pass: drain io_ids + remove from map in one iterator.
        std::mem::take(&mut self.io_ids)
            .into_iter()
            .filter_map(|id| match self.map.remove(&id) {
                Some(TaskEntry::Io(io)) => Some((id, io)),
                _ => None,
            })
            .collect()
    }

    /// The nearest live timer deadline, dropping any whose handle has
    /// already been consumed (the lingering-deadline case).
    pub(crate) fn nearest_timer(&mut self) -> Option<Instant> {
        loop {
            let &deadline = self.timers.keys().next()?;
            // Pop the bucket so the map can be read without aliasing the
            // `timers` borrow, prune consumed handles, reinsert if any live.
            let mut handles = self
                .timers
                .remove(&deadline)
                .expect("the key was just read from this map under &mut self");
            handles.retain(|h| matches!(self.map.get(h), Some(TaskEntry::Timer { .. })));
            if !handles.is_empty() {
                self.timers.insert(deadline, handles);
                return Some(deadline);
            }
        }
    }

    /// Run `f` on every live pending-IO entry (for the park interest set),
    /// passing each one's handle alongside it so a caller can correlate a
    /// readiness result back to the right handle (see
    /// `coro_scheduler::pending_io_interests`).
    pub(crate) fn for_each_io<F: FnMut(i64, &TaskEntry)>(&self, mut f: F) {
        for &id in &self.io_ids {
            if let Some(e @ TaskEntry::Io(_)) = self.map.get(&id) {
                f(id, e);
            }
        }
    }
}
