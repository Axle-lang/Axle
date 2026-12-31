//! The task registry + its scheduling indices, one table per thread.
//!
//! The event loop must answer two questions from this table every round —
//! *which coroutines are runnable* and *when is the nearest timer*. A server
//! built on awaited recursion holds many suspended machines at once, so each
//! answer must cost O(active), not O(total registered handles). [`TaskTable`]
//! keeps the `HashMap` plus a secondary index per question so neither scans
//! the whole table. (IO readiness — *which fds fired* — is answered out of
//! band by the OS event queue in [`crate::io_poller`], not by a table index:
//! a pending IO's `Io` entry simply waits in the map until the reactor takes
//! it by the handle the poller reports ready.)
//!
//! ## Safety model — over-complete, validated on use
//!
//! Every index is allowed to hold **stale** entries (a handle already
//! removed, a coroutine no longer runnable): the consumer re-checks the
//! map and skips anything that no longer matches, so a stale entry only
//! costs a wasted check, never a crash or a wrong resume. What the indices
//! must never do is **miss** a live entry — a runnable coroutine absent
//! from `runnable` would hang. So the maintenance rule is one-directional:
//! *push on every transition that could make something live; never rely on
//! precise removal.* This makes the structure robust against the drift that
//! a precise dual-bookkeeping scheme would risk.
//!
//! Reads (`get`, `len`, `iter`, …) go through `Deref` to the inner map; the
//! mutating and draining operations are [`TaskTable`]'s methods in the `write`
//! submodule beside this file, the one place the indices are kept in step. The
//! wakes a task is owed by something that never writes a row — a deadline, a
//! timer, an offload or a thread finishing — are the `wake` submodule's, and a
//! task whose awaiter gave up on it is the `abandon` submodule's.

#[path = "table_abandon.rs"]
mod abandon;
#[path = "table_wake.rs"]
mod wake;
#[path = "table_write.rs"]
mod write;

pub(crate) use abandon::AbandonedOutcome;
pub(crate) use write::WakeOutcome;

use alloc::sync::Arc;
use core::ops::Deref;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::coro::primitive_wait::PrimitiveWait;
use crate::coro::types::{CoroFrame, CoroOrigin, ResultDrop};
use crate::coro::{CoroTask, IoPollable, OffloadSlot, StashedException};
use crate::hash::FxBuildHasher;
use crate::os_time::Monotonic;
use crate::refusal::LaunchReclaim;
use crate::task::tcb::TaskControlBlock;
use crate::thread_finish::ThreadHandle;

/// What a spawned thread hands back: its widened `i64` result and any
/// exception it raised, captured on the worker (before its thread-local slot
/// dies) so the joiner can re-stash it. `None` on the normal-return path.
pub(crate) type ThreadOutcome = (i64, Option<StashedException>);

/// One registered task — the entry kind decides which consumption verb is
/// legal: a task handle is `await`ed ([`crate::carrier::axle_await`]),
/// which drives whichever backing the entry holds — a stackful task or a
/// coroutine state machine — and a thread handle is `join`ed
/// ([`crate::thread::axle_thread_await`]). The wrong verb raises
/// `IllegalStateException` and leaves the entry in place, so a failed
/// consumption attempt costs nothing. All three share the same handle space so
/// an `i64` handle is globally unambiguous.
pub(crate) enum TaskEntry {
    /// OS thread launched by [`crate::thread::axle_thread_spawn`]. The worker
    /// returns its widened result paired with any exception it raised: a throw
    /// arms the worker's thread-local exception slot and returns normally (the
    /// polling model), but that slot dies with the thread — so the worker
    /// captures the raise into a `Send` [`crate::coro::StashedException`] that
    /// [`crate::thread::axle_thread_await`] re-stashes on the joiner, mirroring
    /// the coroutine `Done` path.
    Thread(ThreadHandle<ThreadOutcome>),
    /// Live coroutine registered by [`crate::coro::axle_coro_create`],
    /// advanced by the event loop.
    Coro(CoroTask),
    /// Finished coroutine awaiting consumption: result (or captured exception)
    /// parked until its awaiter takes it.
    Done {
        result: i64,
        exception: Option<StashedException>,
        /// How `result` must be released — see
        /// [`crate::coro::types::ResultDrop`]. `axle_coro_cancel` releases
        /// it; a normal `await` consumes it instead. `ResultDrop::None` on
        /// the exception path and on every kind the classification does not
        /// cover.
        result_drop: ResultDrop,
    },
    /// Timer future from [`crate::coro::axle_timer_create`] — resolves once
    /// the deadline passes; the event loop parks until the nearest one when
    /// idle.
    Timer { deadline: Monotonic },
    /// Readiness-driven IO future (non-blocking socket op). Its fd is armed on
    /// the OS event queue ([`crate::io_poller`]); the event loop attempts it
    /// only when the poller reports that fd ready. Built by the stdlib's async
    /// natives through [`crate::coro::register_io`].
    Io(Box<dyn IoPollable>),
    /// A machine's wait on a primitive that wakes its own waiters: a lock, a
    /// permit, a latch, a channel, a thread's end. The loop never settles it;
    /// the machine's guard does ([`crate::coro::primitive_wait`]).
    PrimitiveWait(PrimitiveWait),
    /// Blocking work offloaded onto the runtime's bounded worker pool (file
    /// reads, DNS, HTTP — the libuv-style pool side). Unlike a user
    /// [`TaskEntry::Thread`], it is consumed with `await`, and an error
    /// outcome is raised on the consuming thread. The slot is shared with the
    /// pool worker that eventually publishes the job's `OffloadOutcome` into
    /// it — see [`crate::coro::OffloadSlot`] and
    /// [`crate::coro::register_offload`].
    Offload(Arc<OffloadSlot>),
    /// A blocking foreign call a task handed to the pool — see
    /// [`crate::blocker`]. The slot is the same write-once
    /// [`crate::coro::OffloadSlot`] an [`TaskEntry::Offload`] carries; the
    /// variant names the settlement: woken exactly once, by the drain that
    /// replaces the row with a `Done`. Filed by
    /// [`crate::blocker::handoff::submit`] before the task parks.
    Handoff { slot: Arc<OffloadSlot> },
    /// Stackful task built by `carrier::spawn::axle_task_spawn`: its own
    /// stack, its own registers, and the entry to run.
    ///
    /// Not a [`TaskEntry::Coro`]: the two share no field and no lifetime.
    ///
    /// The block is present only while the task is **suspended or runnable**;
    /// while it runs the carrier holds it (see the carrier module's header), so
    /// an absent handle may name a task running on this very thread —
    /// [`crate::thread::axle_task_is_alive`] consults the binding for that.
    Stackful(Box<TaskControlBlock>),
    /// A task of this carrier's that a **peer** carrier is running: the row its
    /// handle keeps while the block, or the coroutine's frame, is the
    /// borrower's.
    ///
    /// A marker rather than a hole: an absent handle reads as one that never
    /// existed. What comes back is a result, not a block — see [`crate::loan`]
    /// and [`crate::settle`]. Not a blockless [`TaskEntry::Stackful`], whose
    /// every reader goes on to take the block.
    OnLoan,
}

impl TaskEntry {
    /// Whether the row is a task still running its program — on a stack, on
    /// loan or as a machine — whose awaiter can only abandon it.
    pub(crate) fn is_live_task(&self) -> bool {
        match self {
            TaskEntry::Stackful(_) | TaskEntry::OnLoan | TaskEntry::Coro(_) => true,
            TaskEntry::Thread(_)
            | TaskEntry::Done { .. }
            | TaskEntry::Timer { .. }
            | TaskEntry::Io(_)
            | TaskEntry::PrimitiveWait(_)
            | TaskEntry::Offload(_)
            | TaskEntry::Handoff { .. } => false,
        }
    }
}

type TaskMap = HashMap<i64, TaskEntry, FxBuildHasher>;

/// One coroutine drained for resumption: its machine and frame, which the
/// scheduler resumes and, once the machine completes or throws, tears down
/// without a second table lookup.
pub(crate) struct RunnableCoro {
    pub(crate) id: i64,
    pub(crate) frame: CoroFrame,
    /// Carried so the scheduler can stamp it on the completed `Done` entry
    /// (see [`crate::coro::types::ResultDrop`]).
    pub(crate) result_drop: ResultDrop,
}

impl RunnableCoro {
    /// `task`'s row as the round resumes it, marking the row running so no
    /// second drain or cancel touches the frame meanwhile.
    pub(crate) fn taking(id: i64, task: &mut CoroTask) -> Self {
        task.running = true;
        Self {
            id,
            frame: task.frame,
            result_drop: task.result_drop,
        }
    }
}

/// A thread `Thread::create` prepared and nothing has started yet: the entry
/// and the argument block `axle_thread_create` was handed, kept until the
/// handle's `run()` launches them.
///
/// Its reclaim is called by a refused `run()`, or when the handle is given up
/// ([`crate::thread::give_up_thread`]). Still here when the table is cleared at the end of
/// the thread body, the argument block is leaked: the state its destructors would read is
/// being taken down too.
pub(crate) struct UnstartedThread {
    pub(crate) entry: extern "C" fn(*mut u8) -> i64,
    /// The argument block's address, carried as an integer because a pointer
    /// is not `Send` and the block crosses to the thread that runs it.
    pub(crate) arg: usize,
    /// What gives the block back if `run()` is refused.
    pub(crate) reclaim: LaunchReclaim,
}

/// What the table held under the handle of a thread nobody will join.
pub(crate) enum GivenUpThread {
    /// It was launched, and may still be running.
    Started(ThreadHandle<ThreadOutcome>),
    /// `run()` was never called.
    Unstarted(UnstartedThread),
}

#[derive(Default)]
pub(crate) struct TaskTable {
    map: TaskMap,
    /// Coroutine handles that may be ready to resume. Over-complete:
    /// `take_runnable_tasks` validates each against the map.
    runnable: VecDeque<i64>,
    /// Stackful task handles that may be ready to run. Over-complete, and
    /// validated by `take_stackful` on the same rule as `runnable` — but a
    /// queue of its own, because draining one must not hand the carrier a
    /// coroutine and vice versa.
    runnable_stackful: VecDeque<i64>,
    /// Pending timer deadlines → the handles waiting on them. A timer leaves it
    /// when its row is removed ([`TaskTable::remove`]); a row replaced some
    /// other way lingers until the idle park prunes it, at worst one early
    /// wake-up. Sorted, so the nearest is `keys().next()`.
    timers: BTreeMap<Monotonic, Vec<i64>>,
    /// Reverse dependency edge: `blocker handle → coroutines parked on it`.
    /// Drained back to `runnable` when the blocker resolves or vanishes.
    waiters: HashMap<i64, Vec<i64>, FxBuildHasher>,
    /// Tasks and machines owed a wake at a deadline, nearest first: one in a
    /// timed wait, or parked on a timer. A timed wait answered early takes its
    /// entry back ([`TaskTable::forget_wake_at`]); a timer's stays, and the wake
    /// it later gives is one wasted look.
    task_deadlines: BTreeSet<(Monotonic, i64)>,
    /// Stackful tasks parked on a dependency that settles without writing this
    /// table — an offload or an OS thread — paired with that dependency. Looked
    /// at once per round; the idle park is woken by the same completion, so the
    /// look follows it rather than polling against it.
    settle_watch: Vec<SettleWatch>,
    /// Stackful tasks whose awaiter stopped waiting (a `.timeout` that expired):
    /// the block stays and runs on, and its outcome is released rather than
    /// filed when it finishes.
    abandoned: HashSet<i64, FxBuildHasher>,
    /// Outcomes of abandoned tasks, waiting to be released outside the table
    /// borrow — releasing one may run a destructor that re-enters the runtime.
    released_later: Vec<AbandonedOutcome>,
    /// Threads `Thread::create` prepared and nothing has started, by handle.
    /// Not rows of `map`: an unstarted thread is nothing a loop can advance or
    /// a verb can consume, and a row would ask every exhaustive reader of
    /// `TaskEntry` what to do with one.
    unstarted_threads: HashMap<i64, UnstartedThread, FxBuildHasher>,
}

/// A stackful task parked on a dependency the table is never told about.
#[derive(Debug, Clone, Copy)]
struct SettleWatch {
    /// The handle the task waits on.
    dep: i64,
    /// The waiting task.
    task: i64,
}

impl TaskTable {
    /// Who asked for the coroutine `handle` to run, `None` when its row is not
    /// a coroutine's.
    pub(crate) fn coro_origin(&self, handle: i64) -> Option<CoroOrigin> {
        match self.map.get(&handle)? {
            TaskEntry::Coro(coroutine) => Some(coroutine.origin),
            TaskEntry::Thread(_)
            | TaskEntry::Done { .. }
            | TaskEntry::Timer { .. }
            | TaskEntry::Io(_)
            | TaskEntry::PrimitiveWait(_)
            | TaskEntry::Offload(_)
            | TaskEntry::Handoff { .. }
            | TaskEntry::Stackful(_)
            | TaskEntry::OnLoan => None,
        }
    }
}

impl Deref for TaskTable {
    type Target = TaskMap;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}
