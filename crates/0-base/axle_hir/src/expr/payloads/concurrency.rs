//! Concurrency payloads: `spawn`, coroutine and join creation, and `await`.
//!
//! Each carries the handover and release facts sema stamps for the task thunk.

use crate::expr::{HirExpr, HirExprKind, UnwindEdge};
use crate::ids::{FunctionId, TypeId};
use crate::naming;
use crate::program::AsyncDropKind;
use crate::stmt::{ArrayElementCleanup, SlotOwnership};
use crate::ty::HirType;

/// Which runtime a launch reaches. Total, so a codegen reader is an
/// exhaustive `match` and a third runtime breaks compilation until it is
/// handled (CONV-003).
///
/// It rides **on the node** (a field of [`HirSpawn`]), never in an
/// `HirNodeId`-keyed side table: `inline_trivial` and generic instantiation
/// renumber what they copy, and a lost entry would read as "this launch is a
/// task" on a launch that should have been an OS thread — a silent loss of
/// parallelism, which compiles and runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpawnRuntime {
    /// `spawn f(args)` — a stackful task on a pooled stack (`axle_task_spawn`).
    #[default]
    Task,
    /// `Thread::run(f, args…)` — an OS thread the runtime creates
    /// (`axle_thread_spawn`).
    OsThread,
    /// `Thread::create(f, args…)` — an OS thread the runtime prepares and does
    /// not start (`axle_thread_create`); the handle's `run()` starts it.
    OsThreadCreated,
}

impl SpawnRuntime {
    /// The verb the source writes for this backing, for a diagnostic or a HIR
    /// dump: the backings share one node and one handle type, so the spelling
    /// is all that tells a reader which door the program went through.
    ///
    /// Every arm is composed from [`crate::naming`], one home per spelling, so
    /// a surface rename cannot leave the diagnostic behind.
    pub fn verb(self) -> String {
        match self {
            SpawnRuntime::Task => naming::SPAWN_KEYWORD.to_string(),
            SpawnRuntime::OsThread => {
                naming::qualified_method_key(naming::THREAD_TYPE_NAME, naming::THREAD_RUN_METHOD)
            }
            SpawnRuntime::OsThreadCreated => {
                naming::qualified_method_key(naming::THREAD_TYPE_NAME, naming::THREAD_CREATE_METHOD)
            }
        }
    }
}

/// What becomes of the value a launched call returns.
///
/// A `Future<T>` hands its `T` to the `await` that consumes it, so the worker
/// widens the value into the handle's `i64` slot. A `Thread` hands nothing on —
/// `join()` yields `void` — so a value widened there would be a value no one
/// ever narrows, and an owned one would leak. The fate is stated here rather
/// than read off [`SpawnRuntime`] by codegen, because what a discarded value
/// needs released is a reading of its type only sema may make (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpawnResult {
    /// Widened into the handle's slot for the consumer to narrow. The only fate
    /// that crosses the slot, so the only one E0729's portability gate reads.
    #[default]
    Handed,
    /// Never consumed: the worker releases it in place, through the kind
    /// [`AsyncDropKind::of_value`] reads off the result type — when the entry
    /// hands its caller ownership of the value. `None` is a value the worker
    /// must leave alone: a scalar, a shape no primitive releases, or a value
    /// the entry may have been handed rather than made (`return p;`), which
    /// its launching frame still releases. Each leaks rather than releases
    /// twice or through the wrong primitive.
    Discarded(Option<AsyncDropKind>),
}

/// How a launch keeps one of its arguments alive for the task's whole run.
///
/// A task outlives the frame that launched it, so an argument the frame
/// releases at its scope exit is a value the task may still be reading. Each
/// argument is co-owned by the task, handed to it, or left with the frame, and
/// which is a reading of ownership only sema may make (CONV-001).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ArgHandover {
    /// The worker does nothing with it: a scalar, a value the callee takes over
    /// through an `own` parameter, or one this frame does not own.
    #[default]
    Lent,
    /// A strong `Shared<T>` reference the task co-owns: the worker drops it once
    /// the target returns, the class naming the destructor of the last drop.
    CoOwned {
        class: Option<TypeId>,
        count: CountSource,
    },
    /// An owned value the launching frame gives up at the launch; the worker
    /// releases it once the target returns.
    Transferred(HandedRelease),
    /// A stdlib handle the launching frame stops closing: a registry index any
    /// number of tasks may name, with no count to say when the last one is done.
    /// Left open rather than closed under a task still using it.
    Abandoned,
}

impl ArgHandover {
    /// `true` when the launching frame no longer releases the argument: the
    /// task releases it, or nothing does.
    pub fn frame_gives_up(&self) -> bool {
        match self {
            ArgHandover::Transferred(_) | ArgHandover::Abandoned => true,
            ArgHandover::Lent | ArgHandover::CoOwned { .. } => false,
        }
    }
}

/// Where the task's reference to a co-owned `Shared<T>` argument comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CountSource {
    /// The frame keeps its own reference, so the launch raises the count once
    /// for the task when it packs the argument.
    Raised,
    /// The argument is a fresh reference nothing else holds (an allocation, a
    /// call result): the task takes that count over and raises none.
    Handed,
}

/// The release a transferred argument is owed once the target returns — the
/// same release the launching frame would have run at its scope exit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HandedRelease {
    /// An owned `string`: `axle_string_free`.
    String,
    /// A single heap object: its class destructor, then `libc::free`. The class
    /// is the object's, whether or not it has a destructor.
    Object(Option<TypeId>),
    /// A dynamic `T[]`: the element walk this cleanup names, then the buffer.
    Array(ArrayElementCleanup),
    /// A struct value whose type owns heap fields: its destructor over the
    /// worker's copy, which the frame reclaims.
    Struct(TypeId),
    /// A stdlib handle-class instance — an `i64` registry index, not storage,
    /// so `free` would be handed a number. The release is the class's native
    /// `__release` ([`crate::naming::HANDLE_RELEASE_METHOD`]), the same call
    /// `drop_insertion` stamps at a handle local's scope exit. Carries the
    /// resolved [`FunctionId`] — read off
    /// [`crate::HirProgram::stdlib_handle_teardowns`] by the pass that stamps
    /// it — so codegen needs no second lookup.
    Handle(FunctionId),
    /// A `dyn Trait` value: the concrete class, hence its destructor, is known
    /// only from the object's type tag, so the worker runs the trait's tag
    /// dispatch (destructor, then free) exactly as the frame's scope exit
    /// would.
    Trait(TypeId),
}

/// The handover an argument has when no analysis wrote one.
static LENT: ArgHandover = ArgHandover::Lent;

/// `Spawn` payload — the launch of a concurrent unit.
///
/// `call` is the target call (free function, method, or constructor), whose
/// arguments are packed into the argument block the worker unpacks. `runtime`
/// is stamped by `hir_builder` at construction, `result` seeded there and its
/// release refined by a sema analysis that also writes `unclaimed_release`,
/// `handover` written by the escape pass; codegen reads them and re-derives
/// none from the callee's shape (CONV-001).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirSpawn {
    pub call: Box<HirExpr>,
    #[serde(default)]
    pub runtime: SpawnRuntime,
    /// What becomes of the call's value. [`Self::launch`] seeds the fate from
    /// the runtime, so an OS-thread launch never defaults to a slot nothing
    /// reads; the release a discarded value is owed is written through
    /// [`Self::set_result`] by `hir_analyses::thread_result_release`, once
    /// instantiation has settled the result type and the entry's ownership
    /// facts are stamped.
    #[serde(default)]
    pub result: SpawnResult,
    /// How each argument of `call` is kept alive for the task's run, by
    /// argument position; read through [`Self::arg_handover`], which answers
    /// [`ArgHandover::Lent`] past the end. Written through
    /// [`Self::set_handover`] by `hir_passes::escape`'s spawn handover, and read
    /// by `drop_insertion` (which withholds the frame's release of what the
    /// task takes) and by codegen (which raises and releases).
    ///
    /// Not persisted: the escape pass rewrites it on every body of every
    /// compilation, carried ones included, before either reader runs.
    #[serde(skip)]
    pub handover: Vec<ArgHandover>,
    /// How the runtime releases a task's value nobody consumes — a handle a
    /// `.timeout` gave up on, whose task settles later. The kind
    /// [`AsyncDropKind::of_value`] reads off the task's result type, kept only
    /// when the launched target is proven to hand its caller ownership of the
    /// value — the proof [`SpawnResult::Discarded`]'s release is kept under.
    /// `None` for a value with nothing to release, for a target that may
    /// return an alias its real owner releases, and for every OS-thread
    /// launch, whose value never reaches a handle. Written through
    /// [`Self::set_unclaimed_release`] by `hir_analyses::thread_result_release`;
    /// read by codegen, which hands it to the task door.
    ///
    /// Not persisted: the analysis rewrites it on every body of every
    /// compilation before codegen reads it.
    #[serde(skip)]
    pub unclaimed_release: Option<AsyncDropKind>,
    /// The release a `Thread` entry's discarded value is owed when
    /// [`Self::result`]'s [`AsyncDropKind`] cannot name it, kept only for an entry
    /// proven to hand its caller the value, written by
    /// [`Self::set_result_release`] from the escape pass's handover stamp and not
    /// persisted.
    #[serde(skip)]
    pub result_release: Option<HandedRelease>,
    /// The cleanups the frame's unwind edge must replay when the launch is
    /// refused — see [`UnwindEdge`]: the task and `Thread::run` doors
    /// raise `IllegalStateException` when the platform cannot give them a
    /// stack, a fault handler or a thread. `Thread::create` raises nothing, so
    /// its edge is never taken.
    ///
    /// Not persisted, for the same reason as [`HirAllocation::unwind`].
    #[serde(skip)]
    pub unwind: UnwindEdge,
}

impl HirSpawn {
    /// A `spawn f(args)` — the pooled stackful task.
    ///
    /// Named rather than built field-by-field so a site states *which* launch
    /// it mints instead of restating the default.
    pub fn task(call: Box<HirExpr>) -> Self {
        Self::launch(call, SpawnRuntime::Task)
    }

    /// The one construction, so a launch cannot disagree with another about the
    /// fields it does not name, and the door for a caller whose backing is
    /// computed rather than spelled.
    ///
    /// The result's fate is seeded from the runtime: a task hands its value on,
    /// a thread discards it with nothing released — a leak, never a value
    /// widened into a slot no one narrows. The release is refined later,
    /// through [`Self::set_result`].
    pub fn launch(call: Box<HirExpr>, runtime: SpawnRuntime) -> Self {
        let result = match runtime {
            SpawnRuntime::Task => SpawnResult::Handed,
            SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => SpawnResult::Discarded(None),
        };
        Self {
            call,
            runtime,
            result,
            handover: Vec::new(),
            unclaimed_release: None,
            result_release: None,
            unwind: UnwindEdge::default(),
        }
    }

    /// Conclude what becomes of the call's value — the one write door of
    /// [`Self::result`] (CONV-040), called by `hir_analyses::thread_result_release`.
    pub fn set_result(&mut self, result: SpawnResult) {
        self.result = result;
    }

    /// Conclude how each argument is kept alive for the task's run — the one
    /// write door of [`Self::handover`] (CONV-040), called by the escape pass.
    pub fn set_handover(&mut self, handover: Vec<ArgHandover>) {
        self.handover = handover;
    }

    /// Conclude how an unconsumed task value is released — the one write door
    /// of [`Self::unclaimed_release`] (CONV-040), called by
    /// `hir_analyses::thread_result_release`.
    pub fn set_unclaimed_release(&mut self, release: Option<AsyncDropKind>) {
        self.unclaimed_release = release;
    }

    /// Conclude how a thread's discarded value is released when its
    /// [`AsyncDropKind`] cannot name the release — the one write door of
    /// [`Self::result_release`] (CONV-040), called by the escape pass's
    /// handover stamp.
    pub fn set_result_release(&mut self, release: Option<HandedRelease>) {
        self.result_release = release;
    }

    /// The handover of argument `index`: [`ArgHandover::Lent`] for a position
    /// no analysis wrote, which is the frame keeping what it passed.
    pub fn arg_handover(&self, index: usize) -> &ArgHandover {
        self.handover.get(index).unwrap_or(&LENT)
    }

    /// The arguments the launch packs, in the positions [`Self::handover`]
    /// indexes: a call's (receiver first for a method), a constructor's, or
    /// the arguments a coroutine creation moved them into. Empty for any other
    /// shape, which sema's launch checks refuse.
    pub fn launch_args(&self) -> &[HirExpr] {
        if let HirExprKind::Call(call) = &self.call.kind {
            return &call.args;
        }
        if let HirExprKind::CoroCreate(create) = &self.call.kind {
            return &create.args;
        }
        self.call.allocation_args().unwrap_or(&[])
    }
}

/// `CoroCreate` payload — the async call site after the
/// async-lowering transform. `resume` is the rewritten async fn
/// (the state machine), `frame_type` its synthesised frame class,
/// `args` the original call arguments, evaluated at the site and
/// moved into the frame's parameter fields.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCoroCreate {
    pub resume: FunctionId,
    pub frame_type: TypeId,
    pub args: Vec<HirExpr>,
}

/// `Async::all(futures)` / the mint half of `await all futures` payload —
/// registers a joined entry (a real `Future<T[]>` handle, fully
/// storable, passable, awaitable later like any other `Future`) without
/// suspending. `futures` is a materialised heap `Future<T>[]` buffer
/// (an `ArrayConcat` single-spread) whose ownership passes to the join's
/// runtime collector.
///
/// `elem_result` is `T`, so the join-resume codegen synthesises narrows each
/// collected child result without re-deriving it from `HirExpr.ty` (CONV-001).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirJoinCreate {
    pub futures: Box<HirExpr>,
    pub elem_result: HirType,
    /// How the join's collector releases a collected `T` it will not hand on
    /// (the join cancelled, or a sibling threw). Stamped by
    /// `hir_analyses::join_release` once no later pass can substitute a type
    /// into `elem_result`; `None` until then, for a `T` with nothing to
    /// release, and for a join whose [`Self::collected`] values are not its
    /// own — a leak on cancel, never a double free.
    #[serde(default)]
    pub elem_drop: Option<AsyncDropKind>,
    /// Whether the values the join collects are its own: `Owned` when every
    /// child is a launch the join's function can see and whose target is
    /// proven to hand its value over, `Borrowed` when any child may resolve to
    /// an alias its holder still releases. Written through
    /// [`Self::set_collected`] by `drop_insertion`, on the natural body where
    /// each child's launch is still a call; read by `join_release`.
    ///
    /// Not persisted: the pass rewrites it on every body it walks, and a body
    /// it does not walk keeps `Borrowed`.
    #[serde(skip)]
    pub collected: SlotOwnership,
}

impl HirJoinCreate {
    /// A join over `futures` whose results are `elem_result`, its release not
    /// yet decided.
    pub fn new(futures: Box<HirExpr>, elem_result: HirType) -> Self {
        Self {
            futures,
            elem_result,
            elem_drop: None,
            collected: SlotOwnership::Borrowed,
        }
    }

    /// The one write door of [`Self::elem_drop`], called by the sema
    /// analysis that decides how the collector releases a discarded result.
    pub fn set_elem_drop(&mut self, elem_drop: Option<AsyncDropKind>) {
        self.elem_drop = elem_drop;
    }

    /// The one write door of [`Self::collected`] (CONV-040), called by
    /// `drop_insertion`, which holds the launch proof.
    pub fn set_collected(&mut self, collected: SlotOwnership) {
        self.collected = collected;
    }
}

/// `future.timeout(ms)` payload — drive the event loop until the future
/// resolves (consume + yield its value) or the deadline hits, in which
/// case the coroutine is cancelled and `TimeoutException` is thrown.
/// Timeout is the coroutine backing's single error channel — caught by
/// the same `try`/`catch` as any other async throw. It reaches
/// `axle_coro_await` only: a stackful entry raises the runtime's
/// `IllegalStateException` shape, like any other wrong-verb call.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAwaitTimeout {
    pub future: Box<HirExpr>,
    pub millis: Box<HirExpr>,
    /// The cleanups the frame's unwind edge must replay when the awaited future
    /// completes exceptionally, or when the deadline throws
    /// `TimeoutException` — see [`UnwindEdge`]. Both exits leave the
    /// frame without running the statement list.
    ///
    /// Not persisted: the list names one frame's owned locals in one build.
    #[serde(skip)]
    pub unwind: UnwindEdge,
}

/// `await future` payload — also minted by `future.timeout(ms)`'s re-entry.
///
/// Consumes the handle through one door. The node carries **no** static
/// backing choice: both execution backings share the single `Future<T>`
/// handle type, so sema cannot know which one minted the entry. The runtime
/// door decides, reading the entry's own kind (`TaskEntry`), and the single
/// `axle_await` call it lowers to dispatches on that.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAwait {
    pub future: Box<HirExpr>,
    /// The cleanups the frame's unwind edge must replay when the awaited
    /// future completes exceptionally — see [`UnwindEdge`].
    /// The exception surfaces at the `await`, not at the call that minted the
    /// future, so this is the site that owns the edge.
    ///
    /// Not persisted: the list names one frame's owned locals in one build.
    #[serde(skip)]
    pub unwind: UnwindEdge,
}
