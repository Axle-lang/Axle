//! Labels of the concurrency lowerings: spawn and await call sites, coroutine
//! frames, the join-all state machine, atomics and the spawn thunk.
//!
//! Names are `<construct>.<role>`; the join-resume machine uses
//! `join_resume.<step>`, and a spawn thunk's helper values use `thunk.*`.

// ── Concurrency: spawn / await ───────────────────────────────────────────────
/// The `axle_task_spawn` call site. The launch labels are named apart (and from
/// [`LL_CORO_CREATE_CALL`]) because they mint different backings into one
/// handle space, and only the label says which one a dump shows.
pub const LL_TASK_SPAWN_CALL: &str = "task.spawn";
/// The `axle_thread_spawn` call site — the OS-thread door.
pub const LL_THREAD_SPAWN_CALL: &str = "thread.spawn";
/// The `axle_thread_create` call site — a `Thread::create` launch, prepared
/// and left for `run()` to start.
pub const LL_THREAD_CREATE_CALL: &str = "thread.create";
/// The call of the function that releases what a launch handed over.
pub const LL_HANDED_RELEASE_CALL: &str = "handed.release";
/// The `axle_await` call site — the one consuming verb of every `Future<T>`.
pub const LL_HANDLE_AWAIT_CALL: &str = "handle.await";
/// The `axle_task_is_alive` peek — `t.isAlive()`, the liveness question.
pub const LL_HANDLE_IS_ALIVE: &str = "handle.is_alive";
/// The `axle_coro_is_done` peek — the async machine's re-entry guard, the
/// readiness question.
pub const LL_HANDLE_IS_DONE: &str = "handle.is_done";
pub const LL_CORO_FRAME_ALLOC: &str = "coro.frame.alloc";
pub const LL_CORO_FRAME_PTR: &str = "coro.frame.ptr";
pub const LL_CORO_STATE_GEP: &str = "coro.state.gep";
pub const LL_CORO_CREATE_CALL: &str = "coro.create";
pub const LL_CORO_START_CALL: &str = "coro.start";
/// The `axle_coro_launch` call site — a `spawn` with no stack.
pub const LL_CORO_LAUNCH_CALL: &str = "coro.launch";
/// `axle_coro_await` inside a `spawn asyncFn()` thunk — the task drives the
/// coroutine it just created to completion on its own task carrier.
pub const LL_SPAWN_ASYNC_AWAIT: &str = "spawn.async.await";
pub const LL_TIMER_MS_SEXT: &str = "timer.ms.sext";
pub const LL_CORO_WAIT_FOR: &str = "coro.wait_for";
pub const LL_CORO_CANCEL: &str = "coro.cancel";
pub const LL_RAISE_TIMEOUT: &str = "coro.raise_timeout";
pub const LL_AWAIT_TIMEOUT_CONSUME: &str = "await.timeout.consume";
pub const LL_AWAIT_TIMEOUT_EXPIRED: &str = "await.timeout.expired";
pub const LL_AWAIT_TIMEOUT_MERGE: &str = "await.timeout.merge";
pub const LL_AWAIT_TIMEOUT_PHI: &str = "await.timeout.phi";
pub const LL_JOIN_FRAME_ALLOC: &str = "join.frame.alloc";
pub const LL_JOIN_STATE_GEP: &str = "join.state.gep";
pub const LL_JOIN_COLLECTOR_GEP: &str = "join.collector.gep";
pub const LL_JOIN_CREATE_CALL: &str = "join.create";
pub const LL_JOIN_FRAME_DROPS: &str = "axle.join.frame.drops";
pub const LL_JOIN_LEN_GEP: &str = "join.len.gep";
/// The load of the length field [`LL_JOIN_LEN_GEP`] addresses. Named apart
/// because LLVM renames the second of two equal names.
pub const LL_JOIN_LEN_LOAD: &str = "join.len.load";
pub const LL_JOIN_RESUME_ENTRY: &str = "join_resume.entry";
pub const LL_JOIN_RESUME_COUNT_CALL: &str = "join_resume.count";
pub const LL_JOIN_RESUME_COLLECTOR_LOAD: &str = "join_resume.collector";
pub const LL_JOIN_BEGIN_CALL: &str = "join.begin";
pub const LL_JOIN_RESUME_STEP_CALL: &str = "join_resume.step.call";
pub const LL_JOIN_RESUME_IS_PENDING: &str = "join_resume.is_pending";
pub const LL_JOIN_RESUME_SETTLED_BB: &str = "join_resume.settled";
pub const LL_JOIN_RESUME_IS_THREW: &str = "join_resume.is_threw";
pub const LL_JOIN_RESUME_PENDING_BB: &str = "join_resume.pending";
pub const LL_JOIN_RESUME_THREW_BB: &str = "join_resume.threw";
pub const LL_JOIN_RESUME_DONE_BB: &str = "join_resume.done";
pub const LL_JOIN_RESUME_RESULTS_CALL: &str = "join_resume.results";
pub const LL_JOIN_RESUME_FINISH: &str = "join_resume.finish";
pub const LL_JOIN_RESUME_COLLECTOR_CLEAR: &str = "join_resume.collector.clear";
pub const LL_JOIN_RESUME_J_SLOT: &str = "join_resume.j.slot";
pub const LL_JOIN_RESUME_JV: &str = "join_resume.jv";
pub const LL_JOIN_RESUME_IN_RANGE: &str = "join_resume.in_range";
pub const LL_JOIN_RESUME_RAW_GEP: &str = "join_resume.raw.gep";
pub const LL_JOIN_RESUME_RAW_ELEM: &str = "join_resume.raw.elem";
pub const LL_JOIN_RESUME_DST_GEP: &str = "join_resume.dst.gep";
pub const LL_JOIN_RESUME_J_NEXT: &str = "join_resume.j.next";
pub const LL_JOIN_RESUME_COND_BB: &str = "join_resume.cond";
pub const LL_JOIN_RESUME_BODY_BB: &str = "join_resume.body";
pub const LL_JOIN_RESUME_LATCH: &str = "join_resume.latch";
pub const LL_JOIN_RESUME_EXIT_BB: &str = "join_resume.exit";
pub const LL_SPAWN_ARGS_ALLOC: &str = "spawn_args_alloc";
pub const LL_SPAWN_ARGS_FREE: &str = "spawn_args_free";
pub const LL_SPAWN_BODY_CALL: &str = "spawn_body_call";
pub const LL_SPAWN_RET_PTR_TO_I64: &str = "spawn_ret_ptr_to_i64";
/// The spawn result crossing into the runtime's uniform `i64` slot.
///
/// One name for every encoding: the kernel's `widen_to_abi64` names its own
/// intermediate steps, so a per-shape name here would describe half of a
/// conversion the reader can see in full.
pub const LL_SPAWN_RET_ABI64: &str = "spawn_ret_abi64";
/// The await result crossing back out of that slot — the mirror of
/// [`LL_SPAWN_RET_ABI64`], and named as one for the same reason.
pub const LL_AWAIT_ABI64: &str = "await_abi64";
pub const LL_AWAIT_TO_PTR: &str = "await_to_ptr";
/// The address an atomic cell's handle names.
pub const LL_ATOMIC_CELL_PTR: &str = "atomic_cell";
/// The null test of that handle.
pub const LL_ATOMIC_IS_NULL: &str = "atomic_is_null";
/// Basic-block label for the access on a live cell.
pub const LL_ATOMIC_CELL_BB: &str = "atomic.cell";
/// Basic-block label reached by a live cell and a null handle alike.
pub const LL_ATOMIC_DONE_BB: &str = "atomic.done";
/// The value an atomic method answers, joined from the cell and the null path.
pub const LL_ATOMIC_PHI: &str = "atomic_value";
/// An atomic load of a cell.
pub const LL_ATOMIC_LOAD: &str = "atomic_load";
/// A compare-exchange's answer.
pub const LL_ATOMIC_CAS: &str = "atomic_cas";
/// The value an `atomicrmw` returns: the cell's content before the step.
pub const LL_ATOMIC_OLD: &str = "atomic_old";
/// The cell's content after a counter step, derived from [`LL_ATOMIC_OLD`].
pub const LL_ATOMIC_NEW: &str = "atomic_new";
/// A flag widened to the byte its cell stores.
pub const LL_ATOMIC_FLAG_WIDE: &str = "atomic_flag_wide";
/// A flag cell's byte narrowed back to a boolean.
pub const LL_ATOMIC_FLAG: &str = "atomic_flag";
pub const LL_SPAWN_RET_BOX_ALLOC: &str = "spawn_ret_box_alloc";
pub const LL_AWAIT_BOX_LOAD: &str = "await_box_load";
pub const LL_AWAIT_BOX_FREE: &str = "await_box_free";
/// Basic-block label for the box-and-return path (no exception).
pub const LL_THUNK_COMPOSITE_BOX_BB: &str = "thunk.composite.box";
/// Basic-block label for the throw-fast-path (exception in flight —
/// return i64 0 without allocating the result box).
pub const LL_THUNK_COMPOSITE_THROW_BB: &str = "thunk.composite.throw";
/// The exception-conditional merge block inside the thunk.
pub const LL_THUNK_COMPOSITE_MERGE_BB: &str = "thunk.composite.merge";
/// Phi node merging the boxed pointer or 0 after the exception check.
pub const LL_THUNK_COMPOSITE_PHI: &str = "thunk_composite_ret";
/// Work block of a discarded result's release, reached only when the target
/// returned normally.
pub const LL_THUNK_RESULT_RELEASE_BB: &str = "thunk.result.release";
/// Continuation after a discarded result's release.
pub const LL_THUNK_RESULT_RELEASE_END_BB: &str = "thunk.result.release.end";
/// Work block that frees the object of a spawned `new` whose constructor raised.
pub const LL_THUNK_CTOR_FAILED_BB: &str = "thunk.ctor.failed";
/// Continuation after the failed-constructor release.
pub const LL_THUNK_CTOR_FAILED_END_BB: &str = "thunk.ctor.failed.end";
/// A discarded result's address, nulled when its target raised.
pub const LL_THUNK_RESULT_OR_NULL: &str = "thunk.result.or_null";
/// A driven coroutine's widened result read back as an address.
pub const LL_THUNK_RESULT_ADDR: &str = "thunk.result.addr";
/// Entry slot a discarded struct result is spilled into before its destructor
/// runs. Named apart from `ll_thunk_arg`: that one numbers a launched argument,
/// and a dump of the thunk must not read the result as one.
pub const LL_THUNK_RESULT_SLOT: &str = "thunk.result.slot";
/// The call releasing a discarded handle-class result: the class's native
/// `__release`, over the `i64` registry index the worker built.
pub const LL_THUNK_HANDLE_RELEASE_CALL: &str = "thunk.handle.release.call";
