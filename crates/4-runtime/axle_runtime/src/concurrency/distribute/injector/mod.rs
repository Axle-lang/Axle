//! The shared injector: how a task minted by one carrier reaches another.
//!
//! Entry: the carrier a task was minted on publishes the task here, in
//! [`publish`]. Exit: exactly one carrier takes it, in [`take`], and runs it on
//! its own thread. Between the two the task belongs to nobody's table — which is
//! why the owner leaves a marker row behind ([`crate::task_table::TaskEntry::OnLoan`])
//! rather than a hole: a handle absent from its owner's table reads as one that
//! never existed, and the owner's own `await` would raise instead of waiting.
//!
//! # Why a queue of its own, and not a carrier's table
//!
//! A carrier's task table is thread-local, and the whole point of this queue is
//! to cross a thread. What crosses is the task and the owner of its row: the
//! task is a block — its stack and registers — or, for a body cut into a state
//! machine, the machine's frame ([`SendTask`]); the owner — a carrier, or a
//! thread outside the pool — is where its result is owed; see [`crate::loan`].
//! Every rule below reads the owner, the handle and the time of the publish,
//! never which of the two crosses.
//!
//! # An awaiter takes its own task back
//!
//! A frame that awaits a task it published, before any peer has taken it,
//! takes it back at once ([`withdraw`]) rather than wait for a peer or for the
//! reclaim below: it has nothing to do until the result exists.
//!
//! # The owner does not take its own task back
//!
//! [`take`] skips a task this carrier owns. A task is published only when a peer
//! exists to run it ([`crate::carrier_registry::lend_target`]), and the owner is
//! the thread that just woke up looking for work: an owner that would also take
//! its own publishing wins that race every time, and the distribution would be a
//! name for code that never runs concurrently. What the owner does instead is
//! wait — for the result on its inbox, which is what its `await` is for.
//!
//! Until [`RECLAIM_AFTER`]: a task no peer took by then is one no peer is free
//! to take — every one of them busy, or blocked in the kernel — and its owner
//! takes it back ([`reclaim`]) and runs it itself. Without that, a pool whose
//! only other carrier is the busy one would hold the task until that carrier
//! came back, however idle the owner sat meanwhile; with it, a published task
//! waits for a peer at most that long. A peer still on its way to the queue
//! holds the reclaim back past the grace, and the owner then parks a grace at
//! a time ([`own_reclaim_in`]) rather than coming back to a refusal at once.
//!
//! # A publish wakes one carrier, the one the task is for
//!
//! An idle carrier parks on **its own inbox** or its own event queue — the doors
//! every wake and result owed to it arrive at — marked as waiting for work
//! ([`crate::coro_scheduler::park_idle`] asks [`has_work_for_me`] first). A
//! publish wakes exactly one of them — the least loaded one waiting,
//! [`crate::carrier_registry::wake_a_taker`], which claims it so the next
//! publish of a burst picks another — by nudging that inbox. Nothing here wakes
//! a carrier the task is not for: a wake that reached every waiting carrier
//! would have each take this queue's lock to find the task gone, once per task.
//!
//! A carrier that takes a task and leaves another takeable one behind passes the
//! wake on before it runs its own: a burst longer than the carriers a publisher
//! could claim, or a claim that was lost, is carried by the takers themselves.
//!
//! # A carrier leaves a task to a less loaded waiting peer
//!
//! A task is placed once, so which carrier takes it decides where it runs for
//! its life. [`take`] therefore asks [`crate::carrier_deference::defers`] first,
//! and a carrier that defers wakes the peer it defers to — the carrier the
//! publish picked may have been this one, or a busy carrier may have come round
//! to the queue first. The rule cannot strand a task.
//!
//! # A wake is never lost, and a park is never indefinite
//!
//! A carrier marks itself waiting before it looks at the queue, and a publisher
//! reads the marks after it has pushed, both around this queue's lock: either
//! the look sees the task, or the publisher sees the mark and nudges the inbox,
//! whose park tests the nudge under the inbox's own lock. The park keeps a
//! ceiling anyway — [`crate::coro_scheduler::idle_park::MAX_PARK`] — so a
//! mistake in that ordering is a late wake rather than a hung carrier.

mod route;

use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;

use crate::coro::types::{CoroFrame, CoroOrigin, ResultDrop};
use crate::coro::CoroTask;
use crate::handle_bind::{HandleOwner, RunOrigin};
use crate::os_time::Monotonic;
use crate::sync::Mutex;
use crate::task::tcb::TaskControlBlock;
use crate::task_table::TaskTable;

pub(crate) use route::{
    has_work_for_me, own_reclaim_in, pass_on_claim, publish, reclaim, take, withdraw,
};

/// How long a published task waits for a peer before its owner may take it
/// back. A design bound: long enough that an idle peer — which takes a publish
/// within one wake — always wins, short enough that a task whose peers are
/// all busy is not held for them.
pub(crate) const RECLAIM_AFTER: Duration = Duration::from_millis(2);

/// A stackful task's block, made movable onto the carrier that will run it.
pub(crate) struct SendBlock(Box<TaskControlBlock>);

// SAFETY: the block has never been switched into — `prepare` laid its resume
// frame and left its `ctx_extra` null, so the arena slot that travels on that
// word has not been minted and the block is bound to no thread. It carries a
// task's own stack, its entry and its argument block, none of which another
// thread can reach: this `Box` is the only capability to it, and publishing it
// moves that capability to the carrier that takes it. A block that *has* run is
// never put here — one that parked stays in the table of the carrier that parked
// it, because only that carrier holds what can wake it.
unsafe impl Send for SendBlock {}

impl SendBlock {
    /// Carry `block` across the injector.
    ///
    /// # Safety
    ///
    /// `block` must never have been switched into — the condition the `Send`
    /// impl above rests on, and one no type here can check.
    pub(crate) unsafe fn new(block: Box<TaskControlBlock>) -> Self {
        Self(block)
    }

    /// The block, back in the borrowing carrier's hands.
    pub(crate) fn into_block(self) -> Box<TaskControlBlock> {
        self.0
    }

    /// The handle of the task this block holds — what a wake names it by.
    pub(crate) fn handle(&self) -> i64 {
        self.0.identity().handle()
    }
}

/// A spawned coroutine, made movable onto the carrier that will run it.
pub(crate) struct SendFrame {
    handle: i64,
    frame: CoroFrame,
    result_drop: ResultDrop,
}

// SAFETY: the machine has never been resumed, so its frame is a plain heap
// block bound to no thread: nothing of it is registered with a reactor, a timer
// or a wait list, all of which only a resume writes. This value is the only
// capability to it, and publishing it moves that capability to the carrier that
// takes it. A machine that *has* been resumed is never put here — it stays in
// the table of the carrier that resumed it, which holds what can wake it.
unsafe impl Send for SendFrame {}

impl SendFrame {
    /// Carry the coroutine `handle` names across the injector.
    ///
    /// # Safety
    ///
    /// `frame` must never have been resumed — the condition the `Send` impl
    /// above rests on, and one no type here can check — and the caller must
    /// give up every other copy of it.
    pub(crate) unsafe fn new(handle: i64, frame: CoroFrame, result_drop: ResultDrop) -> Self {
        Self {
            handle,
            frame,
            result_drop,
        }
    }

    /// The handle of the coroutine.
    pub(crate) fn handle(&self) -> i64 {
        self.handle
    }

    /// The row of the coroutine in the table of the carrier that runs it.
    pub(crate) fn into_row(self, origin: RunOrigin) -> CoroTask {
        CoroTask::unstarted(self.frame, CoroOrigin::Spawned(origin), self.result_drop)
    }
}

/// What a `spawn` hands to whichever carrier runs it: a stack prepared for its
/// body, or the frame of the state machine the body was cut into.
pub(crate) enum SendTask {
    Block(SendBlock),
    Frame(SendFrame),
}

impl SendTask {
    /// The handle of the task — what a wake names it by.
    pub(crate) fn handle(&self) -> i64 {
        match self {
            SendTask::Block(block) => block.handle(),
            SendTask::Frame(frame) => frame.handle,
        }
    }

    /// File the task as runnable in `table`, whose thread owns its row.
    pub(crate) fn file_owned(self, table: &mut TaskTable) {
        let handle = self.handle();
        match self {
            SendTask::Block(block) => table.insert_stackful(handle, block.into_block()),
            SendTask::Frame(frame) => table.insert_coro(handle, frame.into_row(RunOrigin::Owned)),
        }
    }
}

/// One task waiting on the injector for a carrier to run it.
pub(crate) struct InjectedTask {
    /// Whose table holds this task's row, and so where its result is owed: a
    /// carrier, or a thread outside the pool ([`HandleOwner::Unbound`]), whose
    /// inbox [`crate::loan`] keeps for the length of the loan.
    pub(crate) owner: HandleOwner,
    /// The task to run.
    pub(crate) work: SendTask,
    /// When the owner published it — what [`reclaim`] measures the wait from.
    pub(crate) published: Monotonic,
}

/// How the queue's length for one owner just moved.
#[derive(Clone, Copy)]
enum QueueChange {
    /// A task of the owner was appended.
    Gained,
    /// A task of the owner was taken out.
    Lost,
}

/// The queue every carrier publishes to and takes from, and the per-owner
/// counts that keep a look from scanning it.
struct Queues {
    /// The published tasks, oldest first.
    queue: VecDeque<InjectedTask>,
    /// How many of `queue`'s entries each owner published, a row per owner
    /// holding one. Read only to skip a scan that could not have matched — a
    /// carrier's reclaim, the bound on its park, a taker's own entries — so a
    /// count that somehow disagreed with the queue would cost a look its long
    /// way round, never a task.
    owned: Vec<(HandleOwner, usize)>,
}

impl Queues {
    const fn new() -> Queues {
        Queues {
            queue: VecDeque::new(),
            owned: Vec::new(),
        }
    }

    /// How many of the queued tasks `owner` published.
    fn count_of(&self, owner: HandleOwner) -> usize {
        self.owned
            .iter()
            .find(|(who, _)| *who == owner)
            .map_or(0, |(_, count)| *count)
    }

    /// Count one entry of `owner` the queue just gained or lost, dropping the
    /// row once its owner holds nothing here.
    fn count(&mut self, owner: HandleOwner, change: QueueChange) {
        // A linear scan over the pairs rather than a hash map: the owners are
        // the carriers the pool booted plus `Unbound`, so the list is short
        // and lives under a lock that a hash lookup would only make costlier.
        match (self.owned.iter().position(|(who, _)| *who == owner), change) {
            (Some(at), QueueChange::Gained) => self.owned[at].1 += 1,
            (Some(at), QueueChange::Lost) => {
                self.owned[at].1 = self.owned[at].1.saturating_sub(1);
                if self.owned[at].1 == 0 {
                    self.owned.swap_remove(at);
                }
            }
            (None, QueueChange::Gained) => self.owned.push((owner, 1)),
            (None, QueueChange::Lost) => {}
        }
    }
}

/// The process-wide queue, behind the one lock every carrier takes to reach it.
struct Injector {
    queues: Mutex<Queues>,
    /// The queue's length, written under its lock and read without it, so an
    /// empty step skips the lock every carrier contends on. A hint: a stale
    /// zero costs one look, and the pre-park look ([`has_work_for_me`]) always
    /// takes the lock.
    queued: AtomicUsize,
}

impl Injector {
    const fn new() -> Self {
        Self {
            queues: Mutex::new(Queues::new()),
            queued: AtomicUsize::new(0),
        }
    }

    /// Whether the queue is empty, as of its last change — see `queued`.
    fn looks_empty(&self) -> bool {
        self.queued.load(Ordering::Relaxed) == 0
    }

    /// Append `task`, with the lock held.
    fn push(&self, queues: &mut Queues, task: InjectedTask) {
        queues.count(task.owner, QueueChange::Gained);
        queues.queue.push_back(task);
        self.queued.store(queues.queue.len(), Ordering::Relaxed);
    }

    /// Take the task at `position`, with the lock held.
    fn remove(&self, queues: &mut Queues, position: usize) -> Option<InjectedTask> {
        let task = queues.queue.remove(position)?;
        queues.count(task.owner, QueueChange::Lost);
        self.queued.store(queues.queue.len(), Ordering::Relaxed);
        Some(task)
    }
}

/// The process-wide queue every carrier publishes to and takes from.
static INJECTOR: Injector = Injector::new();
