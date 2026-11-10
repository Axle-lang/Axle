# Concurrency — tasks, the event loop, the stackful substrate

**Scope.** How the runtime implements the two concurrency backings: a
**stackful task** — a reserved stack the OS grows, switched to by hand — and a
**per-thread cooperative event loop**.

**The one thing they share.** Both mint into the same `i64` handle space,
behind one handle type `Future<T>`, consumed by one door `axle_await`. Every
handle is minted by `handle_bind::mint_handle` from one process-wide sequence.

```text
spawn f()  ──▶ axle_task_spawn_releasing ──▶ stackful task ──┐
                                                             ├──▶ TASKS (thread_local TaskTable)
async fn   ──▶ axle_coro_create ───────────▶ state machine ──┘        │
                                                                      │
   await h ──▶ axle_await ──────────────────▶ run_step ──┬─ handoff kick ─▶ carrier::drain::settle_round
                                                            ├─ task runnable ─▶ switch in
                                                            ├─ resolved ─▶ take result
                                                            ├─ io wait ──▶ io_poller (epoll/kqueue/IOCP)
                                                            └─ idle ─────▶ park_idle (cap MAX_PARK = 50 ms)
```

## Landing map

| Path | Owns | Enter through |
|---|---|---|
| `concurrency/carrier/` | the loop (`step.rs`), the spawn entry (`spawn.rs`), every consuming wait on a handle (`drive.rs`), the inbox drains a step runs (`drain.rs`) | `run_step`, `axle_task_spawn_releasing` (the task door every `spawn` lowers to) / `axle_task_spawn`, `axle_await`, `axle_coro_await`, `axle_coro_wait_for`, `settle_round`, `wake_round` |
| `concurrency/carrier/id.rs` | which carrier — the leaf id every other carrier module names one by | `CarrierId` |
| `concurrency/carrier/registry.rs` | which carriers exist, which is the asking thread, and each one's inbox | `boot`, `lend_target`, `PeerBody`, `inbox_of` |
| `concurrency/carrier/load.rs` | each carrier's load and phase, and the placement decisions read from them (child of the registry) | `wake_a_taker`, `defers`, `a_peer_may_take`, `waiting_for_work`, `retire` |
| `concurrency/carrier/serve.rs` | the loop a peer carrier runs (`carrier::serve`), handed to the registry by the first spawn | `serve` |
| `concurrency/carrier/deference.rs` | which carrier a published task is for, and when one steps aside (pure, unit-tested) | `least_loaded_taker`, `defers`, `PeerLoad`, `CarrierPhase`, `AtomicPhase::claim` |
| `concurrency/task/handle_bind.rs` | handle minting with the owner encoded in the handle's bits | `mint_handle`, `owner_of` |
| `concurrency/distribute/injector/` | the queue a task crosses on | publish / take, owner-skip, the last look before an idle park |
| `concurrency/distribute/loan.rs` | lending a task and settling what comes back (the `Loan` message itself is the inbox's) | `lend`, `post_completed`, `settle_round`, `discard_unsettled` |
| `concurrency/distribute/settle.rs` | *whose* row a task's handle is | one arm per `Yield` verdict |
| `concurrency/shard.rs` | the Fibonacci shard index, shared by the loan-home and mutex tables | `shard::index` |
| `concurrency/stack/` | reserve, commit, grow, switch, classify a fault; the switch's register record `TaskContext` (`switch/context.rs`); each carrier's idle stacks, the thread-local that holds them and the process-wide overflow pool between them (`pool.rs`) | `block.rs`, `grow.rs`, `pool.rs` (`take_idle`, `give_back`, `teardown`), `switch/` |
| `concurrency/task/` | `tcb::CURRENT`, the one task this thread is running (`TaskContext` re-exported beside it); `fault.rs`, which answers the fault path for that task | the binding the fault path reads |
| `concurrency/task/side.rs` | the routes that leave a task's stack, and the cells they hand back through (`SWITCHER`, the `YIELD` verdict and its `Yield` type) | `resume_into_task`, `park_on`, `park_until`, `park_waiting`, `suspend` |
| `concurrency/task/context_state.rs` | the state a context owns besides its registers and arena — exceptions, profiler frames, the scheduler's `RESUMING` / `PARK_DEP` — as the one value both sides of a switch trade | `ContextState::trade` |
| `concurrency/task/table.rs` | the per-thread registry of in-flight tasks | `TaskEntry`, the four secondary indices |
| `concurrency/task/table_wake.rs` | the wakes a parked task is owed by something that writes no row — a deadline, a timer, an offload or a thread finishing | `wake_at`, `wake_when_settled`, `wake_due` |
| `concurrency/task/table_abandon.rs` | a task whose awaiter stopped waiting: hidden from every verb, its outcome released rather than filed | `abandon`, `row`, `take_released_later` |
| `concurrency/channel/` | the kernel channel a task waits on | `state.rs`, `recv.rs`, `send.rs` |
| `concurrency/coro/` | the coroutine backing | `axle_coro_create`, `_cancel`, timers, offload, join |
| `concurrency/coro/scheduler.rs` (wiring) and `scheduler/` | the reactor step (`reactor_advance.rs`), completion capture (`capture.rs`), registration of a ready future (`registration.rs`), the budgeted reactor look (`look_budget.rs`), the IO raise wording (`messages.rs`), and through `idle_park.rs` the park | `advance_io_round`, `settle_io`, `park_idle`, `MAX_PARK` |
| `concurrency/coro/round.rs` | the coroutine resume engine | `run_one_round` |
| `concurrency/coro/io_poller.rs` | the reactor's `extern "C"` surface into `axle_reactor`, and the two C entries the stdlib socket seam reaches instead | `arm` / `rearm` / `disarm_key` / `wait_ready`, `axle_io_release_socket`, `axle_io_abandon_socket` |
| `concurrency/coro/io_abandon.rs` (child of `io_poller`) | a socket closed on another thread: per-thread mailboxes, the keys each thread armed by socket, the closed marks a thread's first mailbox reads, and the purge that keeps a notice or a mark from outliving its descriptor | `post_abandoned`, `take_abandoned_keys`, `purge_retired` |
| `concurrency/blocker/` | handing a blocking call to a worker — the handoff door alone (`handoff.rs`) | `submit`, `hand_off_blocking` |
| `concurrency/inbox/` | the per-carrier inbox every post lands on (`mailbox.rs`), this thread's slot holding it (`slot.rs`), the waits on it (`notifier_wait.rs`), the messages it carries besides a bare handle (`messages.rs`), and what a thread asks of it before it parks (`park.rs`) — below everything that posts or drains | `CarrierInbox`, `current_inbox`, `Loan`, `take_posted`, `has_outstanding`, `park_in_reactor`, `park_on_inbox` |
| `concurrency/refusal.rs` | every refusal a program's own call earns as an `IllegalStateException` (a wait, join, spawn or lock the runtime cannot honour), worded once as `<door>: <reason>`, the door being the construct the program wrote (`await`, `.join()`, `spawn`…) and never the runtime symbol behind it — a leaf above `marshal` | `refusal::raise`, `refusal::message`, `Door`, `Refusal` |
| `concurrency/resume_cells.rs` | the scheduler's `RESUMING` / `PARK_DEP` cells — a leaf, so the task block that trades them names no coroutine module | `RESUMING`, `PARK_DEP` |
| `concurrency/wait/` | the wait every blocking primitive is built on: a task parks on a `WaitList`, a plain frame registers its inbox there and drives its loop | `wait_until`, `Holder`, `TaskLock`, `TaskSemaphore`, `TaskLatch`, `TaskRwLock` |
| `concurrency/thread/` | the OS thread behind `Thread::run` / `Thread::create` (`os_pair.rs`), `TASKS` (`tasks.rs`), the single-threaded latch (`spawn_latch.rs`) | `axle_thread_spawn`, `axle_thread_create`, `axle_thread_await`, `start_created_thread`, `with_tasks`, `mark_threads_spawned` |
| `concurrency/thread/os_thread.rs` (+ `os_sys_windows.rs`, `os_sys_unix.rs`) | the one seam to the platform's thread API — a leaf of the crate | `os_thread::spawn`, `spawn_then`, `JoinHandle` |
| `concurrency/thread/finish.rs` (`thread_finish`) | an OS thread as the task table files it: the join handle plus what its end owes a waiting frame and the thread that filed it | `ThreadHandle` |
| `concurrency/thread/wake.rs` | where a wake goes when this thread's table could not apply it | `wake_task_homed` |
| `concurrency/thread/spawn_args.rs` | the block that crosses the boundary | `axle_spawn_args_alloc` / `_free` |
| `concurrency/synchronized.rs` + `synchronized/{registry,entries}.rs` | the `synchronized` registry (shards, spares, debug balance counters) and its three C entries: one task-owned `TaskLock` per object | `axle_mutex_lock` / `_unlock` / `_destroy` |
| `concurrency/sync/` | the platform locks the runtime's own state is guarded by, the one-shot, and the first-use gate | `Mutex`, `RwLock`, `Condvar`, `oneshot`, `PublishOnce` |
| `exception/context.rs` | the exception state a switch parks with the leaving context | `ContextExceptions`, `swap` |

## One step runs every phase

`run_step` (`concurrency/carrier/step.rs`) runs **five phases** every step,
rather than the next only when the previous found nothing:

1. the wakes peers carried here — first, since each makes runnable a task a
   peer is blocked on;
2. the handoff drain;
3. the loans come back;
4. a coroutine round;
5. one stackful task.

### The three drains are skipped on an idle step

The three inbox drains run only when something was posted since the last step
(`inbox::take_posted`, the inbox's `posted` flag). An idle step is the loop's
common case, and each drain would take the inbox's lock to find its queue
empty.

No post is lost to the flag:

- a producer raises it under the inbox's lock, after its push and before its
  notify;
- the carrier clears it *before* it drains — a push after the clear raises it
  for the next step, one before it is in this step's drain;
- the park ignores the flag and tests the queues under the lock.

The flag is read with a plain load before the swap that clears it, since almost
every step finds it down. A load too early to see a raise costs one step, never
a park: the park's test under the lock finds the push and returns.

### Why not "skip when starved"

- A coroutine round that keeps reporting progress would otherwise starve the
  task queue behind it for as long as it stayed busy.
- A task that never parks would starve the drain that makes its own dependency
  runnable.

### A busy step still looks at the reactor

The idle park is the only other place readiness is harvested, and a thread
reaches it only once a step makes no progress. A thread whose coroutines resolve
eagerly, or whose tasks never park, makes progress every step, so a socket armed
beside them would never be told it is ready. `run_step` therefore takes a
non-blocking look at the reactor every `STEPS_BETWEEN_REACTOR_LOOKS` steps while
a socket is armed (`coro_scheduler::look_at_reactor_on_budget`), filling `READY`
for the round's `advance_io_round`. A thread with nothing armed pays a counter
update per step and one reactor query per budget.

### The task half runs under the task's own scheduler state

The task half is entered under the task's own `RESUMING` / `PARK_DEP`, carried
on its block and traded with the thread's cells at the switch (see
`concurrency/task/`).

The reason: a drive loop can be reached from inside a coroutine resume (an
unsegmented `f.timeout(ms)` or a ternary `await` stays inline in the machine).
A task entered under that machine's id would have its own `axle_coro_is_done`
record a park dependency for a machine that never awaited the handle.

## `concurrency/stack/` + `concurrency/task/` — the stackful substrate

A task that owns a real stack, suspended by a register save and resumed by the
reverse. It carries no policy: it reserves a stack, lays a resume frame,
classifies a fault, and places two contexts into each other. Which task runs
next is not its business.

**The driver is the carrier.** The folder is self-contained, and
`concurrency/carrier/` is what calls its sequence:

- `axle_task_spawn_releasing` (or `axle_task_spawn`, the same body naming no
  release) prepares the block;
- the step binds `CURRENT` last before the switch in;
- every thread arms its fault path (`task/fault.rs`, reached through
  `carrier::spawn::arm_once`) before it spawns a task, and a carrier the
  registry creates arms itself in `carrier::serve`.

Every contract below reads as an obligation on that driver: what it must do,
and what breaks if it does not.

The resume entry is one of those obligations. `TaskControlBlock::prepare`
takes the entry the resume frame calls as an argument (a `ResumeEntry`) rather
than naming it: the spawn hands it the task side's `resume_into_task`, so the
block names nothing above it and the task side is the only module that knows
how a task leaves its stack.

### Two primitives, and the split is load-bearing

| Primitive | Shape |
|---|---|
| `axle_task_enter(to, entry, arg)` | one-way jump into a fresh stack; never returns |
| `axle_task_switch(from, to)` | symmetric; swaps two live contexts |

`axle_task_enter` is compiled for the arms' own tests alone: production
reaches a fresh context through `init_resume_context` and the ordinary switch
(below), so the one-way half is what the round-trip tests drive.

Folding the first into the second — switching to a context whose resume address
is an entry point — is the shape that looks equivalent and is not: a one-way
jump has no `from` to save, so the day a caller needs the two told apart is the
day all four assembly arms are revalidated. Four arms, one per calling
convention (`x86_64_unix`, `x86_64_win64`, `aarch64_aapcs64`, `aarch64_win64`),
each saving exactly its ABI's callee-saved set.

### `CONTEXT_WORDS` is per-arm, and is not a number anyone may assume

The block that set occupies differs per arm:

| Arm | Words | Why |
|---|---|---|
| `x86_64_unix` | 8 | |
| `x86_64_win64` | 30 | Win64 adds `rsi`, `rdi` and `xmm6`-`xmm15` to the callee-saved set |
| `aarch64_aapcs64` | 22 | |
| `aarch64_win64` | 22 | |

Nor is the resume frame's return slot simply the last of those words: on aarch64
the trampoline address is parked at word 11, below the register pairs the
restore reads. A frame laid for one arm and consumed by another resumes into a
saved register rather than an entry point.

**The round-trip test.** Four arms held together only by a shared shape are
four chances to be wrong about the one part of an ABI that never changes, so
the test is written before anything depends on the switch. It loads a
recognisable value into every callee-saved register the arm names, suspends,
resumes, and fails on the bitmask of whatever came back changed. A typo caught
here costs a test rather than a wrong answer in a program that never mentions
a task.

### The context is six words, and the last four are the reason

`TaskContext` is defined beside the assembly that reads it
(`stack/switch/context.rs`, with the offsets the arms spell asserted on its
fields) and re-exported by `task::tcb`, whose block heads with one.

| Word | Meaning |
|---|---|
| `sp` | the stack pointer to restore |
| `ctx_extra` | opaque; the runtime passes a pointer through it and never reads it |
| `stack_base` | the extent of the stack this context describes |
| `stack_limit` | the other end of that extent — the committed boundary, which moves as the stack grows |
| `stack_reservation` | the bottom of the reservation, Windows' `DeallocationStack` |
| `activation_stack` | Windows' `ActivationContextStackPointer`; `ACTIVATION_STACK_UNSET` means the context carries none |

`ctx_extra` is what keeps "what must be saved" from depending on "what the arena
needs".

**The extent is stored, not passed as a parameter.** A parameter could carry
only the *target's* extent, and the *source's* is the one that must not be lost:
it exists, at that instant, solely in the live platform state (the TEB's
`StackBase`, `StackLimit` and `DeallocationStack` on Windows), it is readable
and not passable, and one left stale is a stack the memory manager grows against
the wrong bounds. So the switch records the extent it is leaving before it
writes the one it is entering, and `TaskControlBlock::into_stack` reads back the
limit the platform moved while the task grew. Only the Windows arms consume the
last four words; on unix the platform already knows, and the unix arms leave them
unread.

### The arena rides on `ctx_extra`

The inlined arena fast path accumulates into five globals, and a rewind reclaims
the chunks they name — so a context that yields without giving the pair up
leaves its objects in the state the next context bumps into, and the next one's
rewind pops the chunk the parked context lives in.

Both halves travel on the word the switch leaves untouched:

- the five globals, through a blob the program registers four operations over;
- the chunk bookkeeping, through the slot that carries them
  (`mem/arena/slot.rs`).

The carrier's own frame is a context too — it is what runs between tasks — so
its slot lives in a thread-local, the frame's `TaskContext` being rebuilt at
each switch site.

**Every switch site parks and restores the context's state.** There are two
sites:

- `switch_in` (`concurrency/carrier/step.rs`), on the way in;
- `hand_state_back`, on the way back — which `park_on`, `park_waiting` and
  `resume_into_task` (`concurrency/task/side.rs`) all leave through.

The same two sites swap the rest of what belongs to a context rather than to a
thread:

| State | Where | Why it travels |
|---|---|---|
| exception state | `exception/context.rs` — the pending slot and the saved payload | a raise armed in one task is never what a sibling's post-call poll finds |
| profiler frames | `profile/tree.rs` / `profile/registry.rs` — the profiler's shadow stack of open frames (`ContextFrames`, `profile::swap_frames`) | a frame a task opened is closed by that task, never by the sibling that runs next on the thread |
| coroutine scheduler state | `task/context_state.rs` — the scheduler half of `ContextState`: the machine a resume in flight belongs to and the dependency that resume found pending | a task parked with a resume of its own on its stack comes back under its own id rather than the carrier's |

All three are one struct with one `ContextState::trade`, which both switch
sites call, so a piece of state added there reaches both.

Whose arena the carrier holds is what `ctx_extra` answers, and the whole of it
is in [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

### Growth belongs to the OS

A stack reserves a megabyte of address space (`StackLayout::DEFAULT`), commits
the top 16 KiB of it, and leaves the bottom page of the reservation uncommitted
for good. On Windows the page below the commit is a `PAGE_GUARD` page and the
memory manager grows the stack itself, exactly as it grows a fiber's, against
the TEB extent the switch keeps current; a thread's `SetThreadStackGuarantee`
leaves the room its handler needs. On unix the runtime's handler commits.
Recycling a stack through the pool decommits what the task grew and re-arms the
guard, so a pooled stack starts every task at its initial commit.

**Where a spent stack goes.** A stack is taken on the thread that spawns and
given back on the carrier that ran the task, usually another.

Each carrier's pool keeps `CACHE_CAP` stacks. Past that, a stack goes to one
process-wide overflow pool of `OVERFLOW_CAP`, and a pool with none of the right
shape looks there before it maps.

So a frame fanning a burst out gets back the stacks its peers ran rather than
mapping one per task. What the pools keep resident is bounded by the two caps,
each stack at its initial commit.

A frame larger than a page could move the stack pointer past the guard in one
step, so every function is compiled with `"probe-stack"="inline-asm"` on a
target whose task stacks grow on a fault: its prologue touches the frame one
page at a time, downwards. Every *defined* function — the spawn thunk and the
folded-in stdlib bodies included, which no declaration-time plan reaches — is
stamped on the finished module (`post_link::stamp_stack_probes`, see
[`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md)).

`stack/grow.rs` classifies a fault into four verdicts, and only one of them
resumes the task:

| `FaultClass` | The fault is | Answer |
|---|---|---|
| `Grows` | in the uncommitted gap above the terminal guard | commit the page, re-run the instruction |
| `Exhausted` | at or below the terminal guard | abort, reservation spent |
| `Committed` | inside a committed page | not growth; the frames are live memory |
| `Foreign` | outside this stack's reservation | not ours; the previous handler decides |

**The guard page is never committed.** The classification tests the address
against `base + page` and not against `base`, which is the difference between
growing into the terminal guard and refusing to.

Everything between the committed boundary and that page is one growth's
business, down to the page the fault landed in rather than one page: a frame
larger than a page faults several at once.

Two ways a growth fails, each with its own message:

- **Exhaustion** aborts naming the task by the handle it was spawned under —
  the spawn is handed an entry address and no source name, so every spawned
  task carries the same name, `task` — and the reservation's size, and never
  writes into the neighbour.
- **A commit the platform refuses *inside* an intact reservation.** One that
  claimed exhaustion for a reservation nobody spent would send a reader to the
  wrong fix.

Both platforms reach that classification through their own fault API:

- **unix** — a `SIGSEGV` / `SIGBUS` handler on a per-thread `sigaltstack` with
  a guard page of its own. A handler for "this stack ran out" that runs on that
  stack faults a second time.

  The action each signal held before (the Rust standard library's overflow
  reporter, a sanitizer, a host program's crash handler) is queried and
  recorded before the install. A fault the resolver declines is handed to it:
  its handler is called, or an `SIG_DFL` / `SIG_IGN` is reinstalled for the
  re-executed fault to meet.

  A handler is called under the delivery its flags asked the kernel for.
  `SA_RESETHAND` resets the signal to the default *before* the call, since a
  handler that returns would otherwise send the re-executed fault back through
  the runtime to itself, forever. The action's `sa_mask` is blocked for the
  call, `SA_NODEFER` leaves the signal itself unblocked, and the thread's mask
  is put back once the handler returns. Linking the runtime takes nothing away
  from what was there.
- **Windows** — a first-chance vectored handler answering
  `EXCEPTION_ACCESS_VIOLATION`, which the OS runs on a stack of its own, so no
  task arms a signal stack there.

  A `STACK_OVERFLOW` carries no address and is dispatched on the stack that
  overflowed. It is attributed to the bound block when its reservation holds
  the handler's own frame, and to none (answered `Unhandled`) when that is the
  thread's own stack.

### A fresh task is reached by the ordinary switch

The arguments cannot ride caller-saved registers through a switch that preserves
none of them, so `Stack::prepare_resume` lays the frame in the committed top of
the stack *before* the first switch, and the switch never learns the task is
fresh: the restore pops the saved block, `ret`s into a trampoline, and the
trampoline calls the entry with the argument parked above itself.

- The frame hangs from the top of the reservation rather than from the commit
  boundary, so a later growth cannot move a live frame.
- Its topmost two words are the entry and the argument.
- On the one ABI whose shadow space sits *above* a callee's return address, the
  trampoline carves that space out below the pair first, because above it is the
  end of the mapping.

### One binding, from the thread's own frame

The fault path's notion of "the current task" is a thread-local (`tcb::CURRENT`),
and a switch is an instruction-level primitive that cannot update one. The
carrier therefore binds the task *before* the switch on the way in
(`carrier::step::switch_in` binds last, after everything that still runs on its
own stack) and clears the binding *after* it on the way back.

A thread binds one task at a time, and always from its own frame. Every loop
that switches a task in runs on a thread's stack: a wait reached on a task's
stack parks the task rather than driving (`carrier::drive::wait_consumed`,
`wait::wait_until`), and `carrier::step::run_one_task` aborts, naming the task,
if it is ever entered with a task bound. So the window on either side of the
switch — the save half pushing, the carrier's code after the restore — runs on
the carrier's own thread stack while the binding names the task. A fault there
is judged against the task's reservation, found foreign, and answered
`Unhandled`, which is the right answer: a thread's stack is the platform's to
grow and to report. The task's own pushes, on its side of the switch, land on
the stack the binding names.

A fault outside the bound task's reservation goes to whatever handled it before
the runtime, never resumed into a fault that would repeat forever.

### The cfg seams

The substrate is `#[cfg]`-split at three seams — the OS files beside `block.rs`
and `grow.rs` (`block_sys_unix.rs` / `block_sys_windows.rs`,
`grow_sys_unix.rs` / `grow_sys_windows.rs`), and the four-arm dispatch in
`switch/mod.rs` that picks
the callee-saved set for the target ABI — so `check_platform_cross.sh` sees the
whole of what differs per target, and any other target is a `compile_error!`
rather than a silent fallback.

### What the switch does not carry

- **No shadow stack.** Every arm resumes a context with a `ret` into a return
  address the *other* stack's `call` pushed, and none switches a hardware
  shadow stack along with `sp`.

  Intel CET's user shadow stack checks each `ret` against its `call`, so the
  first switch under one is a control-protection fault. It is enabled on
  Windows for an image linked `/CETCOMPAT`, and on Linux for a binary whose
  every object carries the `SHSTK` property. The invariant is on the image: a
  program linking this runtime must not opt into a user shadow stack, and
  nothing in the runtime asks the platform whether one is active.
- **Not the TEB's fiber-local words.** A task is not a fiber. Fiber-local
  storage stays the thread's, as thread-local storage does, since a per-task
  block would hand the C runtime one that only `DeleteFiber`'s callbacks
  release.

  The activation-context stack is the shared word that would go wrong, so it
  does travel. Foreign code that activates a context and suspends the task
  before deactivating it would let another task on the same thread pop the
  wrong frame. Each task block owns an `ACTIVATION_CONTEXT_STACK`
  (`stack/switch/activation_stack.rs`), attached once the block's address is
  final, and the Windows arms exchange `TEB.ActivationContextStackPointer`
  (offset `0x2C8` of the 64-bit `_TEB`) through the context's
  `activation_stack` word with the three stack-extent words. A context no switch has
  saved into holds the `ACTIVATION_STACK_UNSET` marker and leaves the thread's
  pointer in place; a saved word, zero included, is written back exactly, so a
  carrier always resumes under the pointer it left. The stack is hand-built:
  cookie numbering starts at one and each attached stack takes a distinct
  non-zero id, as the loader's own stacks do.

  **The frames the loader pushes on it are the loader's to release.** An
  activation pushes a frame the loader allocated, and a deactivation only caches
  it again; a task that leaves without one — cancelled, or finished and taken
  apart by `into_stack` — never calls `DeactivateActCtx`, so its block's
  teardown is the last place its `ACTIVATION_CONTEXT` reference is dropped and
  the cached blocks are freed. `ActivationContextStack::release`
  (`stack/switch/activation_stack.rs`) hands the stack to
  `ntdll!RtlFreeActivationContextStack`, looked up at run time
  (`stack/switch/activation_release.rs`) so that no `ntdll` import joins the link
  line of a program that activates nothing; a host whose `ntdll` does not export
  the routine keeps its frames rather than freeing them on a guess. The routine
  is handed a copy of the structure on the process heap, never the block a task
  owns: the only block it may free is one it could have allocated itself. A stack
  nothing was pushed on reaches none of this — the release is a null test and a
  list test. `Drop` is what calls it, so a cancelled or abandoned task, and a
  thread ending with a task parked, are covered.

  A task that **finishes** hands its block back through
  `TaskControlBlock::into_stack`, which takes the block apart by hand and so runs
  no field destructor: the blocks cached on a finished task's stack are still not
  freed.

  The guarding tests are in `stack/switch/tests/` (the switch, `enter`, the
  two-task interleave, the offset, and the release of a cancelled task's frames,
  with one `arm_<arch>_<family>.rs` of register probes per ABI) and `task/tcb.rs`
  (`prepare` names the block's own stack).

## `concurrency/carrier/` — the loop and its two `extern "C"` entries

The carrier is what a thread becomes when it runs tasks:

- `run_step` — the five phases above, the task half entered under the task's
  own scheduler state;
- `park_idle` when none of them made progress;
- the two `extern "C"` entries the language reaches.

A peer carrier (`carrier/serve.rs`) runs the same `run_step` loop. When a step
advances nothing it takes the idle park (`park_idle`), which waits on the
carrier's inbox until at most the nearest timer.

> **Unverified:** the booting carrier's frame parking no later than the moment
> a task it published becomes its to take back. The park path was not traced to
> confirm the bound.

### `axle_task_spawn_releasing(entry, arg, result_kind, result_dtor) -> i64`

The task door: every `spawn` lowers to it. `result_kind` / `result_dtor` are
the release pair of the task's result — an `ASYNC_DROP_*` discriminant and a
class destructor, the shape `axle_coro_create` takes — run on a result nobody
consumes (a `.timeout` that gave up, a handle dropped unawaited). Sema names a
release only for a target proven to hand its caller ownership of the value
(`HirSpawn::unclaimed_release`); for any other the pair says none, and the
result is left to whoever owns it. `axle_task_spawn(entry, arg)` is the same
spawn naming no release, whose unconsumed owned result leaks; nothing the
compiler emits calls it.

In order:

1. arms this thread's stack-fault path (`arm_once`, once per thread);
2. decides where the task will run (`carrier_registry::lend_target`, below);
3. mints a handle **that carries the carrier owning its row in its own bits** —
   unbound when the spawning thread is no carrier (`handle_bind::mint_handle`);
4. takes a stack from the per-carrier `StackPool` (`stack::pool::take_idle`);
5. prepares the block, handing it the task side's resume entry, and stamps the
   release pair on it (`TaskControlBlock::set_result_release`) — the block
   carries it to wherever the task finishes, and a loan carries it home;
6. files it — in this table, or published to the injector with a marker row left
   behind (`TaskEntry::OnLoan`).

It raises `IllegalStateException` and answers `0` on four refusals:

- the platform refusing the fault handler a task stack needs;
- the platform refusing the stack;
- a stack too small for the first frame;
- a thread whose task table is being destroyed and so cannot file the block
  (the lend path and the local one alike).

Codegen polls the exception slot right after the call, so the raise lands on
the `catch` around the `spawn`.

The handle is minted once the stack is in hand, so a refused spawn spends no
sequence number. Each refusal's message is `refusal::raise(Door::Spawn, …)`'s — `spawn: the
platform refused to reserve a stack` — as every refusal of this runtime is:
`concurrency/refusal.rs` holds one sentence per reason and one spelling per
construct, so `await`, `await all`, `.timeout()`, `.join()` and the rest report
the same reason in the same words. The door is the caller's to name, because a
symbol can serve two constructs: `axle_await` and `axle_coro_await` both answer
for `await`, and the thread launch both `Thread::run` and a created thread's
`.run()` reach is handed its door by whichever called it.

### `axle_await(handle) -> i64`

The only consumption verb for a task, and a door onto
`carrier::drive::wait_consumed`, which every consuming wait shares —
`axle_coro_await` included, which lives beside it in `carrier/drive.rs`: the
choice between parking and driving is the carrier's, so neither the coroutine
engine nor the task side names the other. Two modes, discriminated on
`current_task().is_some()`:

| Frame | Mode | What happens |
|---|---|---|
| inside a task | **parks** | `park_on` (in `concurrency/task/side.rs`) records the dependency and switches back to the carrier; the task resumes where it stopped |
| nobody's task — a synchronous `main`, an OS thread's body, a coroutine resume on a thread's own frame | **drives** | `drive_until_consumed`: the same consume, with a step of the loop and `park_idle` standing in for the switch |

**Before either, an awaiter takes back a task it lent that no peer has taken**
(`loan::take_back` → `injector::withdraw`) and files it runnable in its own
table: it has nothing to do until the result exists, so waiting for a peer —
or for `RECLAIM_AFTER` — only adds latency. The trade is placement: that task
runs on the awaiter's carrier rather than spreading, while the tasks spawned
and not yet awaited still go to whichever peer takes them.

**A plain frame's `sleep` drives too** when its thread has anything the loop
could advance — it is a carrier, its table holds an unsettled row, or something
is on its way to its inbox (`carrier::frame_has_work`): `__axle_sleep` runs
`carrier::drive_until(deadline)` rather than sleeping the thread, so a `main`
that polls a flag its tasks set, between sleeps, does not hold those tasks on a
carrier with no peer to run them. A frame with nothing to run sleeps the thread.

The reason a synchronous `main` can await at all is the second row: the
carrier's context is the frame that called this function.

**No wait on a task's stack drives a loop.** A loop there would run the
carrier's other tasks *above* the waiting one, and a wait cannot return before
every frame above it has: the earliest deadline would wait for the latest, and
a task awaiting one parked beneath it would wait for ever.

So the timed wait behind `.timeout` parks too — on the handle and on its
deadline at once (`park_until`, which registers `TaskTable::wake_at` before the
switch) — and the carrier frame below drives both.

Two consequences:

- every loop runs on a thread's own stack;
- the one task whose block is out of the table while a verb runs is the task
  running it, so its own handle is refused with a named
  `IllegalStateException` rather than waited on.

### `run_one_task`

Takes the block **out of the table** before switching in, so the map holds only
the suspended and the settled; it refuses to run with a task already bound —
the one-binding rule above — switches, clears the binding, and reads the task's
`Yield` verdict.

Every verdict then goes to `concurrency/distribute/settle.rs`, which answers the one
question the loop does not ask: *whose* row the task's handle is.

| Verdict | What `distribute/settle.rs` does |
|---|---|
| `Parked` | re-files the block against its dependency (`park_stackful`) |
| `Waiting` | re-files it with **no queue entry** |
| `Finished` | files the result and returns the stack to the pool |
| `Unrecorded` | aborts: no path in the module performed this switch-out |

`Parked`, in more detail:

- an active dependency routes the block to its waiters;
- a timer also wakes it at a deadline;
- an offload or a thread settles without writing this table, and
  `TaskTable::wake_due` re-checks it each round;
- the block goes back onto `runnable_stackful` only when the dependency already
  has an answer.

A borrowed task that parks stays in the **borrower's** table. The module header
of `distribute/settle.rs` argues why.

`Waiting` has no queue entry because the dependency is a primitive that holds
its own waiters and makes them runnable by handle. The kernel channel is one.
The block is reachable through the handle that primitive keeps, and putting it
on a queue would only have it re-test a predicate nothing had changed.

`Finished` takes the raise the task left in flight. `resume_into_task` captured
it on the task's own side of the switch, before the hand-back traded that
exception state away; the model is polled, so the throw armed the slot while the
task ran. It then returns the stack to the pool, lowers the carrier's load, and
files the result with the release its spawn named:

- `Done` in its own table, when this thread owns the row;
- the owner's inbox (`loan::post_completed`), when another thread does.

## `concurrency/carrier/registry.rs` — the carriers, and where a task runs

Files: `concurrency/carrier/id.rs`, `concurrency/carrier/registry.rs`,
`concurrency/carrier/load.rs`, `concurrency/carrier/serve.rs`,
`concurrency/carrier/deference.rs`,
`concurrency/task/handle_bind.rs`,
`concurrency/distribute/injector/`, `concurrency/distribute/loan.rs`, `concurrency/distribute/settle.rs`,
`concurrency/shard.rs`.

A program runs its tasks on **more than one carrier**. The registry is the one
process-global fact that makes that possible: which carriers exist, which of
them is the thread asking, and the inbox a completion for any of them arrives
on.

The registry is written once, at boot, and published through an atomic
pointer: every later read — on every spawn, wake and loan return — is a load,
never the boot gate's lock.

### Ownership is decided at minting, and rides the handle

`handle_bind::mint_handle` is **one function** because the sequence number and
the owner must not come apart. A handle is a process-global monotone sequence
number in its low `OWNER_SHIFT` bits — from 1; an overflow aborts rather than
wrapping onto the `0` sentinel — and its owner's tag above them: zero for
`Unbound`, a carrier's index plus one otherwise. `owner_of` reads it back from
the handle alone, from any thread, with no table and no lock, and nothing grows
with the handles a process mints.

**Which carrier holds a borrowed block** is decided later, when the injector
hands it over, so it cannot ride the handle and is not kept at all: a waiter
names the inbox of the thread that parks it (`Waiter::Task { handle, home }`),
and a block that has run never moves.

`HandleOwner`:

- `Carrier(id)`;
- `Unbound` — a handle minted by a thread that is not a carrier (`main` before
  a `spawn` booted the pool, a `Thread::run` body — never carrier 0). Its
  row stays on that thread. Its block leaves only as a loan, which records the
  thread's inbox as the result's home (`loan::lend`) and whose wakes reach the
  thread that parked it through the inbox its waiter names, like any task's.

The thread that mints a handle **owns its row**; the carrier that *executes* the
task is a **borrower**, and a borrower never touches a foreign table.

### The pool

`lend_target` is the boot point and the routing answer in one:

- a frame that is not itself a task, on a process that has (or can have) a peer,
  gets `Some(Lender::Carrier(id))` — this thread's own id, since the minting
  carrier owns the row;
- a frame that **is** a task answers `Some` the same way, whichever kind of frame
  asks: what the spawning frame awaits is a handle, and a wake carries the
  completion back across the pool, so a nested `spawn` waits for a peer to take
  its block like any other;
- a thread the registry did not create (`peek_carrier` answers `None`) gets
  `Some(Lender::OutsideThePool)`: its handle is minted unbound and its result
  comes home through the inbox the loan records. Filed locally instead, the task
  would run only when that thread happened to wait on something — never, if
  its body returned first;
- a process with no peer, one running where distribution is switched off, and a
  carrier that has retired all answer `None`, and the spawn files locally.

### Boot

Boot makes the calling thread carrier 0 — unless it is a `Thread::run` worker,
below — and creates the peers: `carrier_count()` carriers in all, the booting
one counted, each peer a thread of its own running the `PeerBody` the first
spawn hands in (`carrier::serve::serve`). The registry names no loop of its own,
because the loop calls back into it.

The peers are created *before* the finished table is published, and that
window is harmless:

- the gate stops only a second builder; a peer already running reads the
  registry as not built (`PublishOnce::get` answers `None` without waiting), so
  every question it asks answers as on a thread outside any pool;
- nothing can be routed through the table until `injector::publish` runs, which
  is after boot returned — so a peer starts, finds nothing, and parks;
- the one write a peer could lose there is its own retirement, when the platform
  refuses its fault path before the table exists. So `serve` waits for the
  publication (`carrier_registry::wait_published`, which takes the builder's
  gate: the build holds it from before the first peer exists until it has
  published) before it arms the fault path, and the retirement lands in the
  published row. The wait is bounded by the build, which only creates threads,
  and answers at once when nobody is building.

The `THREADS_SPAWNED` latch is set before the first peer exists — peers run user
code — and withdrawn if the platform refused every one of them, which leaves a
one-carrier pool and the single-threaded fast paths intact.

The gate is a `sync::PublishOnce<Registry>` and not a `OnceLock`, for the
reason every registry here is a plain `static`: `OnceLock` names
`std::sys::sync::once::futex::Once::call`, an undefined symbol the linker
follows into `std` in every program. Its lock is taken only while nothing is
published: every spawn asks for the registry, and a lock on each ask would
serialise the carriers the pool exists to spread work across. Nothing ends a
carrier in production; the stop flag every peer's loop reads is raised by a
test alone (`Registry::request_shutdown`, compiled for tests).

### A `Thread::run` body is never carrier 0

The booting thread is whatever thread made the first frame-level spawn — and a
`Thread::run` body ends with its body, taking with it the tasks it had borrowed
and left parked in its table: their owners would await a result no thread
produces. So the body the OS-thread door launches marks its thread as a worker
(`mark_worker_thread`, its first statement), and a pool booted from a worker
reserves row 0 as `Retired` — `inbox_of` and `lend_target` refuse it, and no
peer defers to it — and creates its full count of peers beyond it. The worker
is a thread outside the pool, lending what it spawns as `OutsideThePool`, like
`main`.

### A carrier 0 that ends

Any other thread that boots the pool is carrier 0, and ends when its body does
(a foreign thread that spawned first, say). Its teardown:

1. retires its row first — before its task table is destroyed, so no peer
   defers to it, leaves it a task or posts it a result meanwhile;
2. once the table is gone, drops the results still queued for it
   (`loan::discard_unsettled`): the rows they were owed to went with the table.

A retired row is refused by `inbox_of`, so nothing is posted to an inbox no
thread drains, and by `lend_target`, so a spawn from such a thread's last
moments files locally.

A peer that looked the inbox up before the retirement still holds a share and
may post after that drain. The inbox's own drop discards whatever loans it
still holds, on whichever thread lets go of the last share. A thread outside
the pool that ends while a task it lent still runs is the same case: the loan's
home entry is a share of its inbox, the borrower posts into it, and the last
share's drop discards the loan.

What a retired carrier 0 cannot do is re-home the borrowed tasks parked in its
table: a block that has run cannot migrate, so those are dropped with the
table.

### The injector (`distribute/injector/`)

Where a task crosses: a `Mutex<Queues>` whose queue holds `InjectedTask`s. Each
one is the block and the owner of its row, a carrier or `HandleOwner::Unbound`
for a thread outside the pool. Every carrier may take an unbound task and none
may reclaim it. The injector has no condvar, because nobody sleeps on the queue.

Beside the lock sits `queued`, the queue's length written under the lock after
every push and removal and read without it, so a step that would find the
queue empty — `take`, `reclaim`, the owner's own reclaim deadline — skips the
lock every carrier contends on. It is a hint, and only the take paths read it:
a stale zero costs one step's look, which the next step makes up for. The look
a carrier takes before it parks, `has_work_for_me`, always takes the lock,
since that look is what keeps a publish from being missed.

A second piece of state rides that same lock: `owned`, one row per owner
holding how many of the queued tasks it published, dropped once it reaches
zero. It is read only to skip a look that could not have matched — a carrier's
`reclaim`, the deadline `own_reclaim_in` puts on its park, a take whose queue
holds nothing but its own entries — so its whole value is that those three do
not walk a queue the answer was never in, and a count that disagreed with the
queue would cost a look its long way round, never a task.

#### A publish wakes one carrier, the one the task is for

An idle carrier takes the one idle park every thread takes
(`coro_scheduler::park_idle`). That park waits on its **own inbox** — or on its
event queue when an fd is armed, which a nudge of the inbox also ends — and,
around it, marks the carrier as waiting for work (`park_for_work`).

After the push, `publish` calls `carrier_registry::wake_a_taker`: the least
loaded carrier waiting for work (`carrier_deference::least_loaded_taker`) is
**claimed** — its phase moves from `Starting` / `Waiting` to `Claimed` by
compare-and-swap — and its inbox nudged.

```text
publish(task, owner O)
  │  push onto the queue (queue lock)
  ▼
wake_a_taker(skip O)
  │  least_loaded_taker: Starting | Waiting, lowest held
  │  CAS Starting|Waiting → Claimed, then nudge its inbox
  ▼
carrier C wakes ─▶ take()
                     ├─ its own table first?  → spend the claim (pass_on_claim)
                     ├─ owner O's task?       → skip it (O waits for its result)
                     ├─ a less loaded peer?   → defer, wake a taker for it
                     └─ takeable left behind? → wake_a_taker before running
```

**The claim is what makes a burst spread.** A nudge is a flag: ten of them
before the carrier runs are one wake, so without the claim every publish of a
`spawn` loop would pick the same carrier while the others slept.

- A claim another publisher won first sends the pick to the next candidate.
- A claimed carrier that finds nothing becomes a candidate again at its next
  park.
- The claim outlives the end of the wait (`AtomicPhase::stop_waiting` leaves
  `Claimed` alone).

**Where a claim is spent** — one of two places:

| The claimed carrier… | What spends the claim |
|---|---|
| takes a task off the queue | `carrier_registry::note_taken` raises its load and moves it to `Busy` together, under the queue's lock |
| runs a task of its own table first | `carrier::step::next_block` calls `injector::pass_on_claim`, which spends it (`AtomicPhase::spend_claim`, `Claimed` → `Busy`) and wakes another taker for the queued task, skipping this carrier and the task's owner |

The second row exists because the claim was for a publish the carrier turned
away from. A carrier read as busy and empty-handed on its way to the
queue is one its peers do not defer to, and a burst's next task goes to a
carrier that already holds one; a claim left standing over a carrier busy with
its own work would hold the published task for nobody.

`spend_claim` is asked on every switch into a task of the carrier's own and
almost never finds a claim, so a plain load decides before the
compare-and-swap takes the line. The load adds no case: a claim landing after
it is one the exchange would have missed a moment later too, and the carrier's
next take or next wait spends it.

**Nothing else is woken.** A `notify_all` on a shared condvar would have every
idle carrier take the queue's lock to find the task gone, once per task.

#### A taker passes the wake on

`take` that leaves another takeable task behind calls `wake_a_taker` for it
before running its own. A burst longer than the carriers a publisher could
claim, or a claim that was lost, is carried by the takers themselves.

#### `take` skips a task this carrier owns

The owner is the thread that just woke up looking for work, so an owner that
could take back its own publish would win that race every time, and the
distribution would be a name for code that never runs concurrently. The owner
waits for the result its `await` is for instead.

**The awaiter's take-back** is the exception, and it is not a race the owner
wins by looking: an `await` on the very handle a still-queued task carries
removes that one task under the queue's lock (`injector::withdraw`), so a peer
either took it first or never sees it, and a peer a publish claimed for it
finds the queue without it and waits again, as after a reclaim. The awaiter
would otherwise sit idle until a peer arrived. Tasks nobody awaits yet are
untouched, so a burst still spreads.

**The reclaim.** The owner takes the task back after `RECLAIM_AFTER` only when
no peer may still take it (`carrier_registry::a_peer_may_take`: none waiting,
starting or claimed), so a peer slower to boot than the grace does not lose its
task to the owner.

While a peer may still take it, the owner's park lasts at least one more
`RECLAIM_AFTER` (`reclaim_wait`) rather than ending at a reclaim already due:
that reclaim would be refused at once, and the owner would spin for as long as
the peer took to arrive. The peer that takes the task posts its result to the
owner's inbox, which ends the park sooner.

#### No publish is missed by a parking carrier

A carrier marks itself waiting before its last look at the queue
(`injector::has_work_for_me`); the publisher reads the marks after its push;
both happen around the queue's lock. Either the look sees the task, or the
publisher sees the mark and nudges the inbox, whose park tests the nudge under
the inbox's own lock.

The park keeps the `MAX_PARK` ceiling regardless, so a mistake in that ordering
is a late wake rather than a hung carrier.

#### A carrier leaves a task to a less loaded waiting peer

A task is placed once, so where it is taken decides where it runs for life.
`take` asks `carrier_deference::defers`, which holds when both are true:

- this carrier holds unfinished tasks (`CarrierHandle::held`);
- another carrier — neither this one nor the task's owner — will look at the
  queue and holds strictly fewer: one waiting for work (`CarrierHandle::phase`:
  `Waiting`, or `Starting` before its thread has reached its loop), or one a
  publish already claimed and that is on its way there (`Claimed`).

A claimed carrier counts though no pick chooses it: a burst claims every idle
carrier, and a carrier whose task just parked must not read that as nobody to
leave the next task to. A carrier that defers wakes a taker
(`wake_a_taker`, with itself and the task's owner skipped).

No deference goes to a peer that is busy or **retired**. A carrier
whose loop ended — or whose platform refused the fault path, so it never began —
calls `carrier_registry::retire` on every exit of `serve`, before its thread's
teardown. `Retired` is final; without it the row would read as the least loaded
idle carrier for ever, and every loaded peer would defer to a thread that takes
nothing.

The phase is one atomic byte decoded over named tags; a word no tag names reads
as `Retired` (`CarrierPhase::UNKNOWN_BITS_READ_AS`), the phase that attracts no
deference and takes no publish, so a corrupt word can strand nothing.

**A takeable task is always taken by somebody**: the least loaded waiting
carrier never defers, and the owner of a task is never picked for it.

### The loan (`distribute/loan.rs`)

The return half, one channel with one variant. The message type, `Loan`, is
declared by the inbox that carries it (`inbox/messages.rs`); `loan.rs` posts it
(`post_completed`) and settles it (`loan::settle_round`), and names the inbox
rather than being named by it.

| A borrowed task that… | Owes its owner |
|---|---|
| **returns** | `Loan::Completed { handle, result, exception, release }` to the owner's inbox; the owner's next `settle_round` files the same `Done` row a local finish would have written, with the release its spawn named |
| **parks** | nothing — see `concurrency/distribute/settle.rs` |

The exception travels because it must: it was captured on the borrower's thread,
whose slot dies before the owner can read it. The release travels because the
block it was stamped on stays with the borrower, and the owner may have
abandoned the handle meanwhile. A loan whose owner cannot be found is discarded
rather than guessed at: the loan's own `discard` releases the result through that release
pair, where a misdelivered one could be a use-after-free.

**The owner's inbox** is found two ways. A carrier's comes from the registry,
by the owner tag the handle carries. A thread outside the pool has no row
there, so `lend` records its inbox in a sharded home table keyed by handle,
and the one post that answers the loan takes the entry out — or the awaiter's
take-back does, before the task runs. The table holds one entry per such loan
in flight.

**A peek reads a posted result.** `isAlive` runs no step, so a loan whose
result is posted and not yet filed would read alive for as long as the frame
only peeked; `axle_task_is_alive` answers an `OnLoan` row from the inbox's queue
(`CarrierInbox::holds_completion`), which the drain and the peek both reach on
the owner's own thread.

### Why a marker row and not a hole

A handle absent from its owner's table is indistinguishable from one that never
existed, so the owner's own `await` would raise `IllegalStateException` at a task
running perfectly well, and `isAlive` would report a live task as gone.
`TaskEntry::OnLoan` is that marker: every non-owning reader answers "not settled
yet" for the length of the loan.

### What keeps the origin across a park

A borrowed task enters the borrower's own table every time it is requeued after
a park, and from there it is indistinguishable from one of the borrower's own —
same `Box`, same handle, same queue.

So the origin is asked for again at the take (`carrier::step::next_block` →
`loan_origin`), from the handle's owner tag, which names the carrier that minted
it — or, for an unbound handle, from the home table, which holds it exactly
while it is a thread's loan (`loan::is_lent_by_a_thread`): a `Done` row written
on a borrower's table would answer a consume nobody issued while the owner
waited on a row that would never come.

### What a unit test sees

A test binary does not distribute unless a test asks to
(`carrier_registry::distribution_enabled`, a thread-local override on the shape
`spawn_latch::test_override` established): the runtime's own tests drive the loop
from one thread and assert on what that thread's table then holds, and a peer
taking the task first would leave the assertion looking at a table the task has
left.

The distributed path is what a compiled program runs, and the corpus that holds
it is the compile-AND-run one.

## `concurrency/task/side.rs` — the routes that leave a task's stack

The frame a task runs on is not the frame its carrier runs on, and this module is
the half that runs there.

| Entry | Role |
|---|---|
| `resume_into_task` | the entry every task's stack begins at — `Stack::prepare_resume` lays a frame that calls it, so it is reached the way a C function is. It runs the body off the block parked in that frame, records the result in `YIELD`, and hands back. |
| `park_on` | the suspension every consuming wait takes inside a task (`wait_consumed`, under `axle_await` and `axle_coro_await` alike): records the dependency, switches back to the carrier, and re-checks on the way back in, because a wake is a permission to look and never a transfer. |
| `park_until` | the same wait bounded by a deadline — `axle_coro_wait_for` from a task: registers `TaskTable::wake_at(deadline)` before the switch and parks on the handle, so whichever comes first makes it runnable; consumes nothing. |
| `park_waiting` | the one a wait on a primitive that keeps its own waiters takes — the caller has already registered this task with whatever will wake it, so the carrier files the block back with no queue entry, and the task re-reads the predicate it registered under when it runs. |
| `suspend` | the single place that reads the binding and the carrier frame, parks this context's arena on the one control is handed to, and switches. Every route above goes through it. |

**Every route here parks; the carrier frame below is what drives** — the reason
is under `axle_await` above (no wait on a task's stack drives a loop).

**Entry invariant.** A frame running on a task's stack, with this thread's
carrier frame recorded in `SWITCHER`. A null one is control handed to nothing,
which each route refuses with a diagnostic.

`SWITCHER`, `YIELD` and the `Yield` verdict type are declared here, not in the
carrier's step that writes the first and reads the second: the carrier names
the task side to run a task, and a task side that named the carrier back for
its own cells would close a cycle between the two.

**Neither suspension returns** — a task that returned would land on the resume
trampoline's `ud2`, because there is nothing above it to return to.

**`suspend` reads the binding and the carrier frame on each call**, rather than
taking them from its caller: passing the block back to the table between two
parks reconstructs it and mints a new capability to the same address, so a
pointer kept from before that is a pointer the reconstruction invalidated.

Every route parks the live arena on the context it hands control to *before* the
switch (`hand_arena_back`), which is the ordering the carrier's side of the
handoff relies on; the slot's layout is `mem/arena/slot.rs`.

## `concurrency/channel/` — the kernel channel a task waits on

The primitive a user-facing channel is built on, and the reason it exists is the
one thing a task must never do: **block the thread it shares**.

A channel that parked the OS thread on a `Condvar` would be right for two
threads and wrong for two tasks of one carrier. Here a receive with nothing to
take suspends the calling task and hands control back to its carrier, and a
send that finds a full queue does the same until a receive frees a slot; a plain
frame drives its thread's loop instead.

### Birth and closing

`Channel::unbounded()` and `Channel::bounded(capacity)` build an open channel.
`Channel::close()` sets `closed` once — the only transition that matters is the
one into it — and wakes every waiter on both lists, because nothing else ever
will: a receive that then finds the queue empty answers end of stream, and a
parked send answers closed. `close` is idempotent. The stdlib's channel classes
close their kernel when the last handle to it drops, so a channel nobody can
send on any more ends the receives parked on it.

### Capacity is a channel-wide fact, not a rendezvous

`bounded(capacity)` reads a capacity of zero as one. A true rendezvous — a send
completing only once a receiver has taken the value — is a different
synchronisation contract, and answering it anyway fails worse than granting the
slot: a silent deadlock, or every send refused for room the channel in fact has.

`try_send` at capacity answers *full* and never *closed*: the two are opposite
advice to the caller, one saying to come back and the other never to.

### The two verbs that do not wait answer the same questions, flattened

A non-blocking receive still tells an empty queue from a dead channel and takes
the value at the head when one is there, and its pop is a pop: it frees the slot
a parked send waits for and wakes one.

The waiting verbs' answer types are split rather than shared — `SendOutcome` for
the verb that waits for room, `SendAttempt` for the one that does not — because
*full* is a step in the waiting verb's resume path and never an answer to its
caller, so a single type would force it to carry a variant it cannot produce.

### The waiter queues are non-consuming, and the value moves at the return of `recv`

**A wake makes a waiter *ready*:** it carries no value, and the woken task goes
back onto its carrier's runnable queue and re-tests the channel under its lock
when it runs.

What that buys: **no value is ever reserved for a task** — the value a woken
receive takes is the one it finds at the head when it runs, so no two receives
can be handed the same value, and a value never waits on a task that stopped
waiting. The lists are FIFO (`wait::WaitList`), so the longest-parked waiter is
the one a release wakes first.

The sending side follows the rule in the same direction: a task parked with a
full queue holds its own value in its frame, and the wake that releases it
carries nothing — the woken send re-tests, finds room and queues the value
itself.

### `state.rs` — the one lock

Holds the whole of what a receive and a send decide on:

- the values sent and not yet taken;
- the waiters for one (`recv_waiters`) — a task by its handle, a plain frame
  by its thread's inbox;
- the waiters for room (`send_waiters`);

beside it, the `closed` flag that answers whether an empty queue is momentary or
final, and the capacity.

Every release path goes through **the one lock** — a send publishing a value, a
receive popping one, and `close`.

- A receive parked on an empty queue has to hear end of stream, and a send parked
  on a full one has to hear that too, since the two are the same transition:
  `close` owes the two wakes alike.
- A pop is the other direction, freeing the one slot that releases a parked send,
  and it wakes exactly one such waiter per value taken, whether it was a waiting
  receive or a non-blocking one.

The waiters are taken out from under the lock and woken after it is released: a
wake touches the carrier's table, and the woken tasks take this lock again on
their way back in.

### `recv.rs` and `send.rs` — the two resume paths

Both are `wait::wait_until` over the channel's lock: each trip re-tests the
predicate under the lock and parks again when it does not hold. Which of parking
and driving a call takes is decided by the frame that makes it, exactly as
`await` does: a task registers on the list and parks through
`task_side::park_waiting`, and a frame with no task binding — a synchronous
`main`, a `Thread::run` body — registers its thread's inbox on the list and runs
this thread's loop between two looks, parking on that inbox, which the release
nudges.

The waiter is registered under the same lock the other side takes to queue its
value and collect its waiters, so a wake cannot land between the test and the
registration; and the switch follows immediately, so nothing of this thread runs
between the registration and the carrier's filing of the block back.

### A wake finds the thread that parked the task

The task table is thread-local, so a wake runs against the *waking* thread's
table: a send or a receive made on another thread misses the row of a task
parked on this one. The miss is **posted** rather than dropped: the waiter in the
channel's queue is `Waiter::Task { handle, home }`, and `home` is the inbox of
the thread that parked the task, taken when it registered. `wake_task_homed`
applies the wake locally when the row is here and otherwise posts it to `home`,
whose drain makes the task runnable once it has switched out and its row exists.
The section on the wake module below walks it.

The channel itself is shareable; the handle of the task parked on it is not
something the channel ever hands out, so the route only ever carries a wake for
a task that registered itself.

**A thread outside the pool is reached like any carrier.** A task such a thread
took back from the injector, or filed in its own table, parks in that thread's
table, and its waiter names that thread's inbox, so a release from a carrier
posts there. Nothing is looked up by handle: no owner tag could name that thread,
which is why a route keyed on the handle's owner tag cannot deliver the wake.

**A borrowed task is covered by the same route.** A task of carrier 0's running
on carrier 1 that sends on a channel whose receiver is parked in carrier 0's
table spends its wake against carrier 1's table, finds no row, and posts to the
inbox the receiver's waiter named. What the loan path does not do is widen that
reach — a loan carries a block and a result, never a handle a program could name.

## `concurrency/thread/` — the OS-thread pair and the registry

### `axle_thread_spawn` / `axle_thread_await`

`axle_thread_spawn(thunk, args)` runs a thunk on a fresh OS thread — and **raises
`IllegalStateException`** when the platform refuses to create one, rather than
filing a handle nothing will ever run: `axle_thread_await` would block on a body
that does not exist.

- The `THREADS_SPAWNED` announcement made before the launch is withdrawn on that
  path when no thread had ever been announced (`retract_threads_spawned`, see
  [`../../concurrency/thread-world.md`](../../concurrency/thread-world.md)), so
  a program that backs off stays on the
  single-threaded fast paths.
- The args block goes back to the launching site's **reclaim** on that path:
  `axle_spawn_args_free` needs the `size` only that site holds, so every
  launch door takes the function that frees the block and releases what was
  handed over, and calls it before it raises (`LaunchReclaim::refuse`; see
  [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md#a-launch-the-door-refuses)).
  `axle_thread_create` files it with the prepared thread, so a refusal at
  `run()` gives the block back as well.

`axle_thread_await` joins it once the thread has finished. Until then it waits
on the body's finish state (`ThreadHandle::wait_finished`, a `wait::wait_until`
over `FinishState { waiters, filer }`, both in `thread/finish.rs`):

- a task registers its handle and parks;
- a plain frame registers its inbox and drives its loop;
- the body's end wakes every waiter, so neither holds the carrier the joined
  body may be waiting on;
- a task no carrier owns (`HandleOwner::Unbound`) is reached the same way: the
  waiter names the inbox of the thread that parked it, and that inbox counts the
  wait, so the thread's idle park listens where the end's wake is posted.

"The body has ended" is **one fact**: the join handle's own `done` flag, published
by `os_thread` after the outcome and *before* the end hook takes the finish lock.
A waiter tests it under that lock, so one that looked earlier is on the list the
hook drains and one that looks later reads the flag — the finish state holds no
second copy of it to disagree.

The thread that *filed* the body is owed a wake too, since its loop polls the
entry. `launch` counts the body on the filing thread's inbox (`threads_running`,
part of `has_outstanding`), and the body's end uncounts it and nudges the
inbox. The park then waits on the inbox rather than on the poll tick, and a
finished body nobody joined does not pin it there — the count follows the body,
not the table row.

`axle_task_is_alive` is the non-consuming peek, over every backing. The four
`extern "C"` entries and `start_created_thread` live in `os_pair.rs`.

### `thread/os_thread.rs` — the platform thread seam is a leaf

`os_thread` (`concurrency/thread/os_thread.rs`, with `os_sys_windows.rs` and
`os_sys_unix.rs` holding the platform calls) runs a closure on a new OS thread,
publishes its value, and runs a caller's hook once the end is published
(`spawn_then`; `spawn` is the same with no hook). **Invariant: it imports nothing
from `crate::{wait, blocker, inbox, carrier*, task*, handle_bind}`.** The runtime's own
waiting rests on the threads made here, so an edge back into it is a cycle
(`os_thread → wait → carrier → carrier_registry → os_thread`). What a body's end
owes — a wake for a waiter, a nudge for the thread that filed it — is the hook,
and `thread/finish.rs` (`ThreadHandle`, wrapping `JoinHandle` and owning the
finish lock) is the one caller that supplies it. The hook also runs after a body
that panicked, so a waiter is never left for a thread that is gone.

The Windows seams take the kernel32 calls and constants they name in common
from one module, `ffi/win32.rs`: `os_sys_windows.rs` and the sleep's
high-resolution timer in `ffi/os_sleep.rs` take `WaitForSingleObject`,
`CloseHandle` and `INFINITE`, `sync/platform/windows.rs` takes `INFINITE`, the
file shims take `CloseHandle`, and the abort path's unbuffered write
(`win32::write_stderr_unbuffered`) lives there too.

**No `spawn` site lowers to the pair**: the language's `spawn` reaches
`axle_task_spawn`. What lowers to it is `Thread::run` (`axle_thread_spawn`) and
`Thread::create` (`axle_thread_create`, which files the prepared entry and its
argument block without asking the platform for anything, so it never raises;
the stdlib's `Thread.run` native starts it through `start_created_thread`,
which refuses a second start). `Thread.join` is the stdlib native calling
`axle_thread_await` as a Rust function: codegen emits no call to it.

### Also here

- in `tasks.rs`, the **per-thread** task registry (`TASKS`, a `thread_local!`
  `LazySlot<TaskTable>` reached through `with_tasks`, which answers `Option<R>` —
  see "Locks and thread-locals" below — or through `file_into_tasks` for a caller
  that only writes);
- the `THREADS_SPAWNED` latch (`threads_spawned` / `mark_threads_spawned`) the
  stdlib's collection handles read to skip locking while the process is provably
  single-threaded.

### Handle ownership

A handle is consumed on the thread that minted it: its row lives in that thread's
table.

- A task lent to a peer carrier keeps a marker row there while the peer runs its
  block (`TaskEntry::OnLoan`), and the peer holds the block rather than the row —
  a borrowed task is never settled in the borrower's table, which is what keeps
  "the owner's `await` finds it" true across carriers.
- A handle reaching a table that holds no row for it is still a clean throw,
  never a data race: the global monotonic sequence in `task/handle_bind.rs`
  guarantees no two threads mint the same id.

### It is also where a wake is published

`wake_task_homed(handle, home)` is **the one door** that makes a waiting task
runnable. Every primitive's release and a channel's close go through it.

It is published from this module and routed by `thread/wake.rs`, below.

## `concurrency/thread/wake.rs` — where a wake goes

A primitive a task parks on is released by whichever thread runs the code that
releases it, and the table a task parks in is the one holding its **block** — the
borrower's, when the task was handed to a peer before it ever ran, or the
awaiter's, when it took the task back. A miss in this thread's own table is
therefore not a failed wake but a wake owed elsewhere.

- **The waiter names the thread.** A task registering on a `WaitList` records the
  inbox of the thread it is parked on (`Waiter::Task { handle, home }`,
  `inbox::current_inbox()` at registration). A block that has run never moves, so
  the inbox is right for as long as the wait lasts, and nothing is looked up at
  wake time.
- **The local table is tried first, and it is the whole function most of the
  time.** Waking a task this thread is running — the case every channel send,
  every timer and every handoff reaches — is a row in `TASKS`.
- **A miss posts to `home`.** `CarrierInbox::post_wake` queues the handle and
  nudges the inbox; the owning thread's `wake_round` applies it. A post that
  lands while the task has not yet switched out is applied by the next step,
  after `settle::waiting` has filed the row, because nothing on that thread
  drains between the registration and the switch.
- **A dead home is harmless.** A thread that ended (a carrier 0 that returned, a
  `Thread::run` body that finished) leaves an inbox the waiter's `Arc` keeps
  alive; the post is queued there and never drained, and the task went with its
  table.

## `concurrency/thread/spawn_args.rs` — the block that crosses the boundary

`axle_spawn_args_alloc` / `axle_spawn_args_free` box the argument struct a spawn
passes and the frame an `async fn` runs on. Both delegate to `frame_pool`, a
thread-local recycler that serves a same-size block from the freeing thread's
list whether or not the process has spawned, so a loop of `async` calls avoids
repeated `malloc`/`free`.

- `alloc` **aborts** rather than answering null on a positive size: codegen
  writes through the block immediately, so a null would be an unconditional
  segfault.
- Releasing a coroutine frame's drop slots is the work of `teardown_coro_frame`
  in `concurrency/thread/spawn_args.rs`. It walks the codegen descriptor and
  skips any entry whose offset falls outside the frame, so a drifted entry cannot
  free an arbitrary address. Each live slot is released by the `SlotDrop` kind its
  entry names, then nulled. An array slot (`ASYNC_DROP_ARRAY`) is released by
  calling the function the entry's destructor word names — codegen emitted it,
  the runtime knows neither the element walk nor the buffer's tier.
- The coroutine round calls it from its teardown paths (`concurrency/coro/round.rs`).

Its file sits in the `thread/` folder, but it is a crate module of its own
(`crate::spawn_args`), apart from `crate::thread`, because a coroutine frame
never involves a thread: that module decides *who runs*, this one owns only the
memory the two sides pass through.

## `concurrency/task/table.rs` — the per-thread registry

Registry of the in-flight tasks **of one thread**. The instance lives in
`thread/tasks.rs`'s `thread_local!` `TASKS`, so it is reached by a plain borrow, never
a lock.

`TaskEntry` — `Stackful` / `Thread` / `Coro` / `Done` / `Timer` / `Io` /
`Offload` / `Handoff` / `OnLoan`.

**`OnLoan`** is the marker a carrier leaves where a lent task's block was: the
handle stays *pending* rather than absent, so an `await` on it waits and
`isAlive` answers `true`, and every non-consuming reader (`isAlive`,
`axle_coro_is_done`, `try_consume_raw`, `axle_coro_wait_for`,
`axle_coro_cancel`, `wake_handle`) has an arm for it.

Storage and indices:

- a `HashMap<i64, TaskEntry>` (the crate's seedless `hash::FxBuildHasher` over
  the dense monotonic `i64` handle);
- four secondary indices — `runnable`, `runnable_stackful`, `timers`, `waiters` —
  that let the scheduler skip the full scan on each round;
- two wake registries for parked tasks — `task_deadlines` and `settle_watch`
  (`task/table_wake.rs`) — spent by `wake_due` at the start of every coroutine
  round: a timer, an offload and a thread settle without writing a row, so a
  task parked on one is filed with no queue entry and woken when the answer
  has moved, rather than switched into on every step to re-read it;
- the abandoned handles and the outcomes their tasks settled
  (`task/table_abandon.rs`): a verb reads a row through `TaskTable::row`, which
  hides an abandoned task, and `insert_done` diverts its outcome to a release
  the round runs once the table borrow is dropped (`thread::release_abandoned`),
  and the thread's teardown runs before it destroys the table — the outcomes
  sit beside the rows, so dropping the table would free them unreleased;
- the threads `Thread::create` prepared and nothing has started yet.

**The two runnable queues are separate** because the two engines drain them
separately, and `wake_waiters` returns each waiter to **the queue of its own
kind** — a task written into the coroutine queue is skipped there and never runs
again, which is a task parked forever rather than a crash.

**Over-complete by design.** An index may hold a stale handle; the map lookup on
consumption is the correctness check, never a precise-removal invariant. The
`O(N)` → `O(active)` optimisation rides on that.

| Function | Role |
|---|---|
| `wake_handle` | the wake decision for a single handle |
| `wake_waiters` | the same for every waiter of a settled dependency — a handle whose entry is gone rides onto the over-complete queue exactly as a stale coroutine id does |
| `park_waiting` | files a suspended block back with **no queue entry at all**, for a dependency this table holds no row for: the primitive that keeps the waiter is what makes it runnable again, through `wake_handle` |
| `insert_coro`, `insert_stackful`, `insert_io`, `insert_timer`, `insert_plain` | add entries. `insert_plain` is a no-scheduling-index entry — `Thread` / `Offload` / `Handoff` |
| `insert_settled`, `insert_done` | transition an entry to `Done`, waking its waiters — or, for an abandoned task, hand its outcome to the deferred release |
| `park_stackful` | file a parked task back against its dependency: a waiter edge, a deadline wake, or a settle watch; `false` when the dependency already has an answer and the task stays runnable |
| `take_stackful` | removes and returns the next runnable block, so it is absent from the map for as long as the carrier runs it |

**There is no IO index**: "which fds fired" is answered by `io_poller`, and the
reactor takes the entry by handle (`remove_io`).

An `Offload` is driven by `is_finished` rather than by a round; a `Handoff` is
not, which is the whole of what separates the two kinds — see
`concurrency/blocker/` below.

## The coroutine backing

Files: `concurrency/coro/`, `concurrency/coro/scheduler.rs` and `scheduler/`,
`concurrency/coro/idle_park.rs`, `concurrency/coro/round.rs`,
`concurrency/coro/io_poller.rs`.

One cooperative **event loop per thread**, split into focused sub-modules.

| Module | Holds |
|---|---|
| `coro/types.rs` | `CoroTask` (resume fn + owned frame) and `SlotDrop` (how a frame slot is released at teardown: a value, an array, or a join's collector), `THREAD_POLL_TICK`; it re-exports `ResultDrop` (declared in `concurrency/result_drop.rs`), `StashedException` (declared in `exception/stash.rs`) and the `RESUMING` / `PARK_DEP` cells (declared in the leaf `concurrency/resume_cells.rs`; a switch parks them with a context, through `task/context_state.rs`), which the task block reads without naming the coroutine engine |
| `concurrency/result_drop.rs` | `ResultDrop` — how a discarded value is released (a resolved handle's result, a join's element), decoded once from the ABI discriminant a coroutine, task, join element or inbox loan carries |
| `coro/io.rs` | `IoPollable` trait (`interest` / `try_complete`), `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` (stdlib entry points for non-blocking socket ops) |
| `coro/offload/outcome.rs` | `OffloadOutcome` and the write-once `OffloadSlot` a worker publishes into |
| `coro/offload/pool.rs` | the **elastic** pool draining one job queue, libuv-style: `OFFLOAD_POOL_SIZE` workers kept for good, one more started when a job finds none idle, up to `OFFLOAD_POOL_MAX`, and a grown worker idle for `IDLE_RETIRE` leaving. A worker is reused across jobs and drains its exception slot around each one — and it names no process-wide state, so a test drives its own instance |
| `coro/offload/gate.rs` | the first-call gate, a `sync::PublishOnce`: `pool()` starts, `started_pool()` only peeks, without a lock |
| `coro/offload/mod.rs` | `register_offload`, `submit_handoff` (the second submit door), `has_pending`, `wait_for_completion` |
| `coro/consume.rs` | what a wait asks of a handle — `consume_or_raise`, `try_consume` / `try_consume_raw` — and `axle_coro_cancel` (runs the handle's `ResultDrop`, or abandons a live task). The waits themselves are the carrier's: `wait_consumed` (a task parks, a frame with no task drives this thread's carrier step until `handle` resolves), behind `axle_coro_await`, and `axle_coro_wait_for` (behind `.timeout`: a task parks on the handle and the deadline, a frame drives the same step deadline-bounded; only an OS-thread handle raises) live in `carrier/drive.rs` |
| `coro/join.rs` | the `await all` collector over a set of child tasks (`axle_join_begin` / `_step` / `_count` / `_results` / `_finish`; wait-for-ALL, raise-first-by-array-order) |
| `wait/sleep.rs` | `sleep_in_task`, the one task-side sleep — a timer awaited, which the program's own `sleep` (`ffi::__axle_sleep`) reaches |
| `coro/create.rs` | `axle_coro_create(resume, frame, size, frame_drops, frame_drop_count, result_kind, result_dtor)` (registers a state machine, ownership of the frame transfers to the table), `axle_timer_create`, `axle_coro_is_done` (non-driving peek; an absent handle — unknown, consumed, abandoned, the running task's own, or no table — answers ready so the consume raises; records a `PARK_DEP` when seen not ready during a resume) |

### A cancel that lands on a coroutine the round holds

`take_runnable_tasks` marks the whole batch `running` before any member
resumes, so a cancel issued during the batch — a `.timeout` expiring, a join
cancelling its children — can find its target out with the round. It is not
dropped: `axle_coro_cancel` sets `cancel_requested` on the row and bumps the
`CANCEL_REQUESTS` counter. The round compares the counter with its value at the
start of a pass; once it moved, each member is asked before it resumes (a
flagged one is skipped, its frame torn down) and each outcome at settle (a
flagged row is removed instead of filed, waking its waiters). A machine that
finished in the resume that took the request releases its result and captured
throw, since nothing awaits them. Everything owned is released after the table
borrow, as a cancel outside a round releases it.

### `coro/io_poller.rs` declares the reactor rather than holding it

The `extern "C"` entry points of
[`axle_reactor`](../../../../crates/4-runtime/axle_reactor/README.md), which owns
the thread-local persistent `Poller` from the `polling` crate (epoll / kqueue /
event ports / IOCP behind one API) and answers `arm` / `rearm` / `disarm_key` /
`disarm` / `wait_ready` over oneshot registrations keyed by the handle. A handle
is one registration carrying a set of waiter keys: `disarm_key` releases one
waiter and `disarm` the whole handle, which is what the last key's release
leaves.

The stdlib socket seam (`native/net/sys/sock.rs`) never names the reactor. It
reaches the two C entries this module exports — their spellings in
`axle_common::abi::io_symbol` — because a registration belongs to the carrier
that armed it, and a socket can be dropped or closed from any thread:

- `axle_io_release_socket`, from `Sock::drop` before the descriptor closes, so
  a registration never outlives the handle it names. It drops the dropping
  thread's registration alone — a pending IO future holds its own share of the
  `Sock`, so the last drop happens on the carrier that settles it — and deletes
  every close notice still naming the socket from every thread's mailbox, and
  its closed mark, so neither can be read as the close of the next socket to
  take the number;
- `axle_io_abandon_socket`, from a `close()` that leaves the descriptor to
  futures still holding it: the socket is marked closed and posted to every
  event-loop thread's mailbox (`coro/io_abandon.rs`) and each one's wait is
  ended, and each thread's next `wait_ready` drops its own registration on that
  socket and answers the keys it held as ready, without blocking. A thread that
  arms the socket before it has a mailbox reads the mark when its mailbox is
  minted, so the close is not lost to it. The round attempts those futures,
  which find the socket closed and settle with the raise their awaiters catch.
  The full mechanism is in
  [`../../concurrency/io-reactor.md`](../../concurrency/io-reactor.md).

The queue is a crate of its own because `polling` reaches `std`: across a C
boundary it is invisible to this crate's dependency graph, and the archive weighs
nothing in a program that names no `axle_reactor_*` symbol.

**`arm` and `rearm` answer `Armed::{Watching, Unwatched}` rather than nothing**:
readiness is the only thing that ever attempts a pending IO operation again, so
an fd no queue watches is an operation no round can advance, and every caller
settles it as a raise instead of parking on it.

### `coro/scheduler.rs` — the reactor step and the park

`scheduler.rs` is wiring over `scheduler/`: `reactor_advance.rs` owns `advance_io_round` and the orphan settlement, `capture.rs` owns `settle_io` and `capture_pending`, `registration.rs` `register_ready`, `look_budget.rs` the budgeted look, and `messages.rs` the wording of the three IO raises. The park — `park_idle` /
`park_idle_until`, capped by `MAX_PARK` = 50 ms — is its child
`coro/idle_park.rs`, re-exported from it. The coroutine resume engine
(`run_one_round`) lives in `coro/round.rs`.

The park has no fd to watch when the pending work is a timer, a thread join, an
offload or a handoff, so it **picks the wake that fits** — the first row that
holds, a pure decision (`ParkSignals::door`) unit-tested apart from any park:

| Outstanding | Park on |
|---|---|
| an armed fd | the event queue — and anything posted to the inbox ends that wait too, through the queue's notifier |
| a handoff, a lent task, a carried wake, a frame registered on a primitive, an OS thread this thread filed | the carrier's own inbox |
| an offload | the pool's process-wide completion `Condvar` |
| nothing of the above, on a carrier of the pool | the carrier's own inbox, which a publish nudges |
| none | a plain sleep to the nearest deadline |

**The notifier.** A thread blocked in the kernel's event queue cannot hear a
condvar, so `CarrierInbox::park_in_reactor` installs a clone of the queue's
`Arc<Poller>` (`axle_reactor_notifier`, held as `io_poller::ReactorNotifier`) in
the inbox's state under its lock, only after finding nothing arrived. Every
producer (`nudge`, `kick`, `post_loan`, `post_wake`, a thread's end) notifies it
while it is installed, still under the lock; a notify sent before the wait blocks
makes it return at once. It is dropped when the park ends, so no notifier
outlives the queue it names.

The inbox wins when both are outstanding — its kick is what wakes *this* thread
for its own work, where a completion reaches a condvar shared by the whole
process — and the offload it passes over is not stranded by the choice: it is
re-checked at the `MAX_PARK` cap like everything else there.

Either way the tick stretches from the short `THREAD_POLL_TICK` to `MAX_PARK`, on
the argument that the wait has a real wakeup behind it.

**A park that ends at a deadline is served at the clock's resolution.** When
the park's length is a deadline something is owed — a timer of this table, a
task's own wake, a `wait_for` cap — rather than a tick, a reclaim or the
ceiling (`ParkEnd::Deadline`), the inbox door goes through
`inbox::park_on_inbox_until`. Where a condition variable's timeout is served
at the scheduler's tick (`COARSE_WAIT`: Windows), the park waits on the inbox
until one tick short of the deadline and sleeps the last tick on the
high-resolution sleep, after a look at the inbox. A post landing inside that
last tick waits at most the tick — the bounded price of a task's `sleep(1)`
lasting a millisecond rather than a scheduler period. Where the wait is
already precise, `COARSE_WAIT` is zero and every park stays on the inbox.

A throwing machine's in-flight exception is captured into `Done { exception }`
and re-stashed via `__axle_throw` when its awaiter consumes the handle.

## `concurrency/blocker/` — a task handing a blocking call to a worker

A blocking call with no readiness fd a `poll(2)` could subscribe to — a name
lookup, a synchronous network round trip — cannot run on a carrier: it would park
the whole thread and with it every task sharing it. Such a call goes to the
offload pool, the submitting task parks, and the carrier keeps running its other
tasks until the work is done.

- `blocker/handoff.rs` is the door (`submit`, `hand_off_blocking`), and all the
  folder holds: nothing below it names it.
- `concurrency/inbox/` is where the completion lands — a module of its own,
  below everything that posts to it or drains it.
- `concurrency/carrier/drain.rs` is the carrier's side: `settle_round` turns a
  kick into a settled row, `wake_round` applies a wake a peer carried here.

Two doors submit to the pool: the coroutine client (`register_offload`) and
`submit_handoff`, which is what `hand_off_blocking` reaches. The coroutine path
is the first. The second is what `axle_stdlib`'s blocking natives call, so an
accept, a connect, a read or a write, a name lookup or a `Process.waitFor`
leaves the carrier rather than parking it — every one goes through one helper
(`native/net/blocking.rs`) so a new one cannot route differently by accident.

### The door answers by value

`hand_off_blocking` (`blocker/handoff.rs`) is the one door, `pub` for
`axle_stdlib`'s natives to reach with their values already in hand — a socket
pair, a resolved address — and it answers them back by value rather than
widened into a handle.

The closure runs in the calling frame, with no handoff filed, only when the
thread has no task bound and an empty task table (`may_run_in_place`). Anywhere
else it goes to the pool.

A generic `T` has no reading on a call that raised, so the door answers
`Option<T>`: **`None` is a claim about the caller's exception slot — the pair is
armed** — and `Some(value)` is the only way a value comes back. Two cases reach
it: a closure that raised (a raise arms the worker's slot and returns, so a value
exists and is simply not the answer) and a closure that panicked (the worker
funnels the unwind into an error outcome so the pool survives and the caller
still reads a diagnostic).

The value itself rides a cell beside the outcome on both paths, never the
outcome's widened result: an error outcome is what the consume path raises from,
and it drops the result and its release on the floor — a value parked there
would leak. One allocation per blocking call, against the syscall the call
wraps. The in-place arm asks `axle_has_exception` rather than answering the value
it already holds, so the two paths answer the same question, and it reads the
slot without consuming it — the caller's own poll still finds the pair.

The exception crosses as a `(class, message)` pair lifted off the worker's own
slot, armed on the carrier by the drain, and read by
the poll the boundary's caller makes after the call — which is why the raised
case hands a value back rather than unwinding through the Rust frame.

**A Rust caller decides what the armed pair becomes.** `None` says the slot is
armed; it does not say the caller must leave it alone. The stdlib helper has
two doors over it:

| Door | Does with `None` | For a native whose surface… |
|---|---|---|
| `offload` | maps it to `AxleError::AlreadyRaised`, which the shim's raising helper leaves alone, so the armed pair reaches the caller's own post-call poll | declares the raise |
| `offload_or` | answers a fallback value, and takes the armed raise off the slot and frees it | declares none — a raise left armed would be polled by the next unrelated call that does poll, and caught as its own |

### Only the carrier touches the task table

A worker runs a closure and publishes an outcome; it never reaches into a table,
never names a handle it was not given, and never wakes a task. What it does
instead is push the handle onto the submitting carrier's inbox and notify it —
the one thing the two threads share — and the carrier's own `settle_round` turns
each kick into a settled row. The table is thread-local, so this is not a style:
a worker writing to it would be writing to its own.

A carrier id and a registry exist, and one lookup: a task of this carrier's may
be running on a peer (`concurrency/carrier/registry.rs` above), and the result
then has to find its way back to the inbox the carrier drains.

Who touches a table:

- the owner is still the only writer of its own rows — a borrower posts a result
  on the owner's inbox and touches nothing else;
- the registry exists so a result can *name* a carrier, never so a task can move;
- a parked borrowed task stays where it parked, because everything that can wake
  it is the borrower's; see `concurrency/distribute/settle.rs`.

### The round

1. `submit(work)` counts the handoff on the inbox (`note_submitted`), files
   `TaskEntry::Handoff { slot }` on the submitting thread, and hands the pool a
   job carrying the inbox clone and the handle.
2. The count and the row both land before the job reaches the pool: a kick for
   a row nobody filed is a result dropped on the floor, and a kick counted after
   the job was handed over could leave the counter permanently non-zero — not a
   lost pass, but every later park of that carrier paying the long ceiling for a
   handoff already settled.
3. The worker publishes into the slot and *then* kicks, the same order the pool's
   broadcast keeps, so a woken carrier always has an outcome to read.

`settle_round` (`carrier/drain.rs`) drains the inbox and, per kicked handle, reads the published
outcome and files it through `insert_settled` — the same single-acquisition
settle the IO round uses, and the same call that runs `wake_waiters`, so the
parked task is made runnable by the settle itself. A handle that is not a
`Handoff` row (consumed or cancelled while the job ran) is dropped from the queue
and counted as settled all the same.

### `concurrency/inbox/` — one lock for every queue

| File | Holds |
|---|---|
| `mailbox.rs` | `CarrierInbox`: the queues, the counters and the producers' and carrier's doors on them |
| `slot.rs` | this thread's one inbox, and the `install` a spawned carrier takes |
| `notifier_wait.rs` | the two waits on an inbox: its condvar, and the event queue's notifier |
| `messages.rs` | what a peer posts beside a bare handle — `Loan`, which the loan round reads and does not define |
| `park.rs` | `take_posted`, `has_outstanding`, `park_in_reactor`, `park_on_inbox`, `park_on_inbox_until` (a deadline park, its last coarse tick slept precisely) — what a thread asks of its own inbox before it parks |

It names none of its users: the worker pool, the loan round, the registry, the
thread world and the carrier all reach it. It reaches only the locks, the
sleep, the exception capture a `Loan` carries and the event-queue notifier it
parks on.

`CarrierInbox` holds **every** queue behind one lock — the kicked handles, the
loans a peer posted, the wakes a peer carried here — beside the `look_again`
flag a nudge raises and, while a park waits on the event queue, that queue's
notifier. Outside the lock sit one `Condvar`, the `posted` flag a step reads
before draining (above), and five counters:

| Counter | Counts |
|---|---|
| `outstanding` | handoffs in flight |
| `lent` | tasks of this carrier's a peer is running |
| `wake_pending` | wakes a peer carried here and the drain has not taken |
| `waiting` | waits of this thread registered on a primitive — a plain frame's, or a parked task's |
| `threads_running` | OS threads this thread filed whose body has not ended |

**One lock for the queues is the point rather than an economy**: a park tests
this thread's whole inbox for emptiness, so queues behind separate locks would
let a result land between the test of one and the park on another. Any counter
being non-zero is the same question to a park — is there something under way
elsewhere whose completion arrives here — which is what `has_outstanding`
answers to `park_with_cap`.

**The inbox is created once per thread, on first use.** The registry routes a
result to the inbox it names, so a carrier must drain that one:

- a peer calls `install` with the inbox the registry built for it, as its first
  statement;
- the booting carrier adopts it when it has none yet.

`install` adopts its argument only on a thread that has no inbox. On one that
already has, the argument is **not** adopted and any other copy of it is
drained by nobody — which is why a peer installs before anything on its thread
can build one. The `Arc` is cloned into a job, never moved out of the slot.

### A late wake still lands, and the drain is idempotent

A kick that arrives after the park returned is not lost — the handle stays queued
and the next round's drain takes it — because the park keeps its `MAX_PARK`
ceiling and its caller re-checks readiness whatever woke it. The inverse, a
notify nobody was parked for, costs the same bounded wakeup. The push and the
notify happen under the inbox's own lock, so a wake cannot slip between a carrier
finding the queue empty and its committing to the park.

### One pool, two submit doors

`pool.rs` carries a second submit door and a `Completion` enum naming where a
finished job's outcome goes:

- the coroutine client publishes and broadcasts the process-wide condvar;
- a handoff publishes and kicks one carrier's inbox.

Only the broadcast kind moves `in_flight`, since that counter is what
`has_pending` reads to decide whether a park on the *completion condvar* can pay
off, and a kick never notifies it. Lazy start and the first-call gate apply to
both doors alike.

## `concurrency/wait/` — waiting without holding the thread

The one mechanism every blocking primitive of the runtime is built on. A carrier
runs many tasks on one thread, so a wait that blocks the thread — an OS mutex, a
condition variable — stops every task sharing it, the one that would end the
wait included. A wait here is two things, chosen by the frame that makes it,
exactly as `await` is:

- **a task** registers its handle on the primitive's `WaitList` (FIFO) and
  parks; the release that can satisfy it wakes the handle through
  `thread::wake_task_homed`, and the task re-tests on resume. A wake is a permission
  to look, never a transfer.
- **a plain frame** — `main`, a `Thread::run` body — has no stack to park, so it
  registers its thread's inbox (`Waiter::Frame`) on the same list and runs its
  thread's loop between two looks at the predicate, parking on that inbox. The
  release wakes the entry by nudging the inbox, so a frame sees a release as it
  happens; `waiting` on the inbox keeps the park on the inbox rather than on a
  tick — and counts a parked task's wait the same way.

| File | What it is |
|---|---|
| `drive.rs` | `wait_until` / `wait_until_deadline` over a primitive's `Mutex`, its predicate and the list a waiter registers on; `wait_until_spinning`, the locks' bounded spin before that wait |
| `closed.rs` | `Closed`, the answer of a wait whose primitive was released, `Openness`, a primitive's open/shut state, and `or_closed`, the one rule that a satisfied wait outranks the closure |
| `holder.rs` | `Holder`: who holds or waits — a task by its handle, a plain frame by its thread |
| `list.rs` | `WaitList` and the `wake` / `wake_all` that release it after the lock is dropped |
| `lock.rs` | `TaskLock` — re-entrant, task-owned; what `synchronized` and `ReentrantLock` are |
| `rwlock.rs`, `semaphore.rs`, `latch.rs` | `TaskRwLock`, `TaskSemaphore`, `TaskLatch` |

**A `WaitList` is FIFO, each waiter at most once, and constant time amortised.**

- The order makes a release that wakes one waiter fair.
- The uniqueness keeps a waiter that parks, is woken, finds the primitive taken
  and parks again from queueing twice — and later spending a release's one wake
  on itself.
- The queue keeps arrival order, and a map gives each registered waiter the
  ticket of its one live entry. Leaving removes the map entry and leaves the
  queue entry behind, superseded: skipped by whatever takes from the queue, and
  swept once the superseded entries outnumber the live ones, so each sweep is
  paid for by the removals that made it necessary.

**A wait looks before it waits.** `wait_until` polls once before it builds a
waiter identity, so a primitive that answers at once — a free lock, an open
latch, a queued value — costs one critical section and never touches the
frame's inbox. The natives of `std/concurrent` go one step further: they try
on a borrow of the registered primitive and take the `Arc` share a parked wait
needs only when the try fails
(`crates/5-stdlib/axle_stdlib/native/concurrent/waiting.rs`).

**The locks spin briefly, then park; a release frees, it does not hand over.**
`TaskLock` and `TaskRwLock` record the thread a hold was taken on. A refused
acquirer whose holder took its hold on another thread looks again a few times,
with doubling pauses (`wait_until_spinning`), before it registers and parks: a
short section on another carrier ends sooner than a park plus a cross-thread
wake, and an acquirer that never parked is owed no wake. A holder on the
acquirer's own thread cannot run while it spins, so that case parks at once. A
release frees the lock and wakes the longest waiter, which looks again; handing
the lock to it instead would keep the lock idle for the whole cross-thread
wake, and a contended loop would pay that latency once per acquisition.

**`TaskRwLock` wakes only who can proceed.** Readers and writers wait on two
lists. The last reader out wakes one writer — a reader only waits while a
writer holds or is in line, so a writer is the one that can go. A writer's
release wakes the next writer in line if there is one, and otherwise every
waiting reader at once. Waking everyone on every release would re-park all but
one of them each time, a cost that grows with the number of waiters.

Each read hold is recorded against its `Holder`. A `read_unlock` from a holder
with no read hold is refused, rather than spending another reader's hold and
letting a writer in beside it. A holder that already reads takes another read
hold past a writer in line, which would otherwise wait on that very hold.

**Ownership is the task's, not the thread's.** Keying a lock's owner on the
thread would make two tasks of one carrier the same owner, so the second would
walk into a critical section the first is parked in. A coroutine resumed on a
thread shares the thread's `Holder::Frame`, which is sound only because no
coroutine reaches a primitive: every one is declared `@wait(parks)`, and
entering `synchronized` is refused alike in an `async fn` (E0767).

A timed wait registers on the primitive from either frame, and the predicate and
the deadline are read in one critical section, so "ran out of time" is never
answered to a wait a release had already satisfied. A frame parks for at most
its deadline. A task is owed a wake at the deadline as well
(`TaskTable::wake_at`, registered before the switch like the list entry), so
whichever comes first — the release or the deadline — makes it runnable.

**Nothing polls.** A task's wait is counted on its thread's inbox for as long as
it is parked (`CarrierInbox::waiting`, held across the park beside the list
registration), exactly as a frame's is: `has_outstanding` is then true, the
thread's idle park picks the inbox door, and the wake `wake_task_homed` posts to
the waiter's home ends the park at once. That includes a thread join from a task
no carrier owns (`HandleOwner::Unbound`, `ThreadHandle::wait_finished`) — a
thread outside the pool that has taken its task back and parks it on a list. A
wait whose park did not listen on the inbox would sleep the idle park's tick
before it saw the post, which is the cost the count removes.

**A primitive closes when its owner lets go.** `TaskLock`, `TaskRwLock`,
`TaskSemaphore` and `TaskLatch` each carry a `closed` flag and a `close()` shaped
like `Channel::close`: set once under the lock, every list drained, the wakes
issued with the lock released, idempotent.

A wait answers `Result<_, Closed>`, and the predicate says *satisfied first*. A
wait whose condition holds is answered even on a closed primitive, so a closure
takes nothing away. One that is not satisfied answers `Closed` instead of
registering again.

A write waiter that leaves the line without the lock gives its place back, or the
readers it was stopping would stay stopped.

The stdlib's `__release` closes before it drops the registration's share
(`native/concurrent/{latch,locks}.rs`). A task parked on the primitive holds a
share of its own, so the release frees nothing under it. With its owner gone,
nothing would ever satisfy it.

The verbs declaring `InterruptedException` (`waitFor`, `waitForWithTimeout`,
`acquire`) raise it on `Closed`. `lock`, `readLock` and `writeLock` declare
nothing and return without the hold.

## `concurrency/synchronized.rs` — the `synchronized` registry

One `Arc<TaskLock>` per key (the object's address), **sharded**, so
`synchronized` is re-entrant for the task that entered it and excludes every
other task — on this carrier or another.

The shape:

- the registry is `[Mutex<ShardMap>; MUTEX_SHARD_COUNT]` (16 shards, each map on
  the crate's seedless `hash::FxBuildHasher`);
- the key is routed to its shard by Fibonacci hashing (`shard::index` — multiply
  by the odd 64-bit golden-ratio constant, keep the top bits — shared with the
  loan home table, so two process-wide maps cannot be indexed by two
  different spreads) rather than a bare mask, since heap-address keys cluster in
  their low bits under a fixed-stride allocator.

Inside a shard the same clustering is what `hash::FxI64Hasher::finish` folds out:
multiplying by an odd constant carries entropy *upwards* only, so an aligned
address keeps its zero low bits all the way to the bucket index a table picks
with them, and every monitor in a shard would probe from bucket 0.

The shard lock is held to find or insert the key's `Arc` and to try the lock;
only a contended entry leaves with a share and waits, on the `TaskLock`, outside
it. An unlock releases the `TaskLock` and moves the key's liveness count in one
section of the shard lock — the order the acquire takes the two in — and wakes
the waiter it owes after leaving it. An evicted lock that is free and unshared
goes to the shard's few spares (`SPARE_LOCKS_PER_SHARD`), which the next new key
takes, so an uncontended `synchronized` neither allocates on entry nor frees on
exit, while the registry stays bounded by the locks held concurrently.

The C entries are `axle_mutex_lock`, `axle_mutex_unlock` and `axle_mutex_destroy`.
They live in `synchronized/entries.rs`; the shards, spares and debug counters in
`synchronized/registry.rs`; `synchronized.rs` is the `//!` and the wiring.

**`axle_mutex_destroy` never removes an acquired entry.** An entry is evicted by
its last unlock, so one still present has an outstanding acquisition; removing
it would make the holder's unlock raise `UnknownLock` and let the next acquirer
of a reused address walk past the exclusion. Destroy removes an entry only at a
zero count and is otherwise a no-op, which no codegen path reaches today (no sema
pass synthesises `MutexDestroy`).

## `concurrency/sync/` — the locks the runtime and the stdlib are built on

`Mutex<T>`, `RwLock<T>` and `Condvar`, taken straight from the operating system,
plus three things built on them: a one-shot (`sync/primitives/oneshot.rs`), the
first-use gate every lazily built process-wide value sits behind
(`sync/primitives/publish_once.rs`, below), and the one thread identity a plain
frame's `wait::Holder` is keyed on (`sync/platform/thread_id.rs`).

They guard the runtime's own state for the few instructions a critical section
of it lasts. A wait a program makes is `concurrency/wait/`'s, never one of
these.

Every one of the primitives is **`const`-constructible**, which is the property
the rest of this page turns on: a registry that must outlive any one call is a
plain `static` with no first-use gate.

**The module is `pub`, and that is not a convenience** — `axle_stdlib`'s natives
take these too. A second lock implementation in the archive set is a second crate
reaching `std`, which is the whole of what this seam exists to prevent.

| Module | What it is |
|---|---|
| `sync/primitives/oneshot.rs` | one value handed from one thread to another, once: what a worker answers a blocking call's caller with where a timeout needs the answer or its absence |
| `sync/primitives/publish_once.rs` | `PublishOnce<T>`: a `&'static T` built on first demand under a lock and read through a published pointer, without it, ever after — the carrier registry's and the offload pool's gate |
| `sync/platform/thread_id.rs` | a counter minted per thread, stable for its life and **never zero**, since callers spend `0` on "no owner". Not `std::thread::ThreadId` (opaque, no stable integer extractor) and not a raw `pthread_t` (not an integer on every target). |

### Why the runtime owns them rather than borrowing a locking crate

A general one builds its own parking lot, that parking lot needs a first-use
gate, the gate is a `Once`, and `Once` is an undefined `std` symbol in the object
carrying this crate's `extern "C"` entry points — an edge the linker follows into
`std` in every program the compiler produces.
Locks built on the platform's own primitives need no gate: their initialised
state is a constant.

### The four properties

- **Total.** No poisoning, no `Result` on lock. The primitives are not re-entrant
  and are released by the thread that took them — `MutexGuard` / the two `RwLock`
  guards are `!Send` for exactly that reason. Re-entrance is layered above them,
  by `wait::TaskLock` for the language's `ReentrantLock` and `synchronized`.
- **`try_lock` on the mutex**, so a caller that must not block can ask instead
  of arranging its own flag beside the lock — the flag being a second piece of
  state the lock does not serialise. The reader/writer lock carries none: its
  only callers guard runtime state for a few instructions, and a program's
  `tryReadLock` / `tryWriteLock` are `wait::TaskRwLock`'s.
- **A waiting writer stops the next reader.** `RwLock` counts writers waiting,
  and a reader arriving while one is queued parks behind it rather than joining
  the readers already inside. Without that, a steady stream of readers is a
  writer that never runs, and the failure is invisible: nothing errors, one
  thread simply stops making progress.
- **Two `sys` seams, and the platform lives nowhere else** — the shape `os_thread`
  and `os_time` already follow, so `check_platform_cross.sh` can hold the line.
  Windows: `SRWLOCK` + `CONDITION_VARIABLE` from `kernel32`, whose zero value is
  the initialised state. Unix: a `futex(2)`-parked mutex, reader/writer lock and
  notification counter, four bytes each. A unix without `futex` gets the same
  primitive with a bounded nap in place of the park — correct, because every
  waiter re-checks its own condition in a loop, at the cost of periodic polling.
  That fallback is the only `cfg` inside the seam.

**A futex park names one word, and it must be the word the condition is on.**
The reader that stops behind a waiting writer waits for `writers_waiting` to
fall, so it parks on `writers_waiting` with the value it just read — never on
`state`.

Parking on the other word is not a slower wait but a permanent one. A writer
that takes and releases the lock between the two loads leaves both words at
zero and sends its wake to `state`, which arrives before the reader is parked.
The reader then sleeps on a value that already holds, with the lock entirely
free and nothing left that will ever touch that word.

Passing the observed value is the other half: a change landing between the
load and the wait makes the futex return instead of parking, so the wake cannot
be missed.

The obligation that follows: whoever brings `writers_waiting` back to zero
wakes it, because `unlock_exclusive`'s wake goes to `state` and no reader is
listening there.

**`SRWLOCK` rather than a futex on `WaitOnAddress`**: the address wait lives in an
API-set DLL whose import library a `windows-gnu` toolchain does not always carry.

## Thread teardown: what can still run user code goes first

Every per-thread cache here sits behind a `LazySlot` holding a raw pointer, so
nothing is released by a destructor, and `thread_teardown::run` collects the
releases at the end of every thread the runtime spawns. The order runs one way:
whatever can still run user code goes first, and a participant that releases
*into* another's cache goes before that cache.

1. **The carrier row** (`carrier_registry::retire`), so no peer defers to the
   thread, leaves it a task or posts it a result while its table is destroyed.
   On a thread that is no carrier it does nothing.
2. **The task registry** (`thread::teardown`). A parked task's block releases
   its arena as it drops, which runs the destructors registered there — user
   code that may throw, drop a socket or allocate into the recyclers — so every
   cache below must still be live.
3. **The live arena's finalizers** (`arena::axle_arena_run_finalizers_to(0)`),
   user code for the same reason, before the reactor, the handoff inbox and the
   sleep object they may reach; the arena's memory goes later.
4. The exception payload, the scheduler's ready set and the reactor queue; the
   results peers already posted to this thread (`loan::discard_unsettled`, read
   off the inbox, so before it); the carrier's idle stacks
   (`stack::pool::teardown` — mappings, which a slot that only forgot its
   pointer would leave reserved to the process); the inbox, the fault stack,
   the sleep object, the arena, the frame pool — and **the two block recyclers
   last**, since the exception message buffer releases into the string
   recycler.

The main thread never calls it: process exit reclaims the same memory, and
nothing runs afterwards that could observe the difference.

## Lazy statics: only where the initialisation costs something

Four process-wide structures could each sit behind a `OnceLock`, which names
`std::sys::sync::once::futex::Once::call`, the same `std` edge as above. So the
question is whether each one needs a first-call gate at all.

| Static | Gate? | Why |
|---|---|---|
| the `KEYS` static of `synchronized` | **no** | a `HashMap` built with `HashMap::with_hasher` is a `const fn` and an empty map allocates nothing, so it is a plain `static` built at compile time: the shard array of empty maps. There is no first-call branch left to take. |
| `exception::registry::EXCEPTION_REGISTRY` | **no** | same argument — the class table behind a const-constructed `sync::RwLock`. |
| `coro::offload::gate::POOL` | **yes** | starting it spawns `OFFLOAD_POOL_SIZE` OS threads, which a program that never offloads must not pay for. |
| `carrier_registry::REGISTRY` | **yes** | booting the pool creates OS threads, which a program that never spawns a task must not pay for — and it latches `spawn_latch::mark_threads_spawned` for the same reason the offload pool does. |

**Both gates are one type.** `sync::PublishOnce<T>` is a const-constructed
`sync::Mutex<()>` beside an `AtomicPtr<T>`. `get_or_build` reads the published
pointer first and returns it without the lock; only while nothing is published
does it take the lock, read the pointer again under it, and build — the lock
held **across** the construction is what makes two racing first callers start
one pool instead of two, where a loser discarding its own would leave workers
parked on a queue nobody can reach. `get` is the lock-free peek that never
builds. The readers are hot — every spawn asks for the registry, every idle
park probes the offload pool — and a lock taken on each of those asks would
serialise the threads they run on.

- The cell's racing and lock-free properties are pinned beside it
  (`sync/primitives/publish_once.rs`) on a value cheap enough to build more
  than once: by the time any test looks, the real pool is already started.
- Only `lend_target` reaches `boot`, so the first frame-level spawn is what boots
  it and a `peek_carrier` never does.
- Both the pool and the registry are leaked: the cell publishes a `'static`
  reference and is never dropped, so neither is what it holds.

### Only a submission starts the pool

`register_offload` and `submit_handoff` (the second door, which
`blocker::handoff::submit` reaches) are the callers of `pool()`.

Every *probe* goes through `started_pool()`, which reads the slot without
building. The probes are `has_pending`, which the idle park runs on each round,
and `wait_for_completion`. `inbox::has_outstanding` keeps the same rule on the other
side: it reads this thread's inbox only if one already exists, so a carrier that
has submitted nothing never builds one.

**The distinction is the whole point of the gate**: a probe that started the
pool would give an async program with no offload in it `OFFLOAD_POOL_SIZE` OS
threads and would latch `spawn_latch::mark_threads_spawned`, taking every collection handle in
the process off its single-threaded path for the rest of the run — and nothing
about the program's behaviour would say so.
`crates/4-runtime/axle_runtime/tests/offload_pool_laziness.rs` holds it, in its
own process because the property is about the state before anything offloads.

## Locks and thread-locals: `with_tasks` and `with_poller` answer `Option`

`TASKS`, `POLLER` and `EVENTS` are `const`-built `thread_local!`s carrying no
destructor, so their storage always answers and "this thread has none" does not
arise.

The answer is nonetheless an `Option`, kept so each caller states, at the call
site, the answer it would give with no table and the direction that answer
runs. It is not a link-size measure: on a `const`, drop-free key the
accessor cannot refuse, and in the shipped archives (built with
`-Cpanic=immediate-abort` by `tools/build-libs.sh`) a refusal would be an abort,
never `std`'s panic reporter — so the runtime uses `LocalKey::with` on such
thread-locals freely elsewhere.

So `with_tasks<R>` (and the reactor's own `with_poller<R>`, in `axle_reactor`)
answer `Option<R>`, and each caller names the answer it gives with none — chosen
so the loss is **loud** rather than silent:

| Caller | Answer with none |
|---|---|
| a registration that cannot be filed | leaves its handle absent, and every consuming verb answers an absent key by raising `IllegalStateException` rather than parking forever. That reasoning is carried once by `thread::file_into_tasks`, which is what the write-only callers use. |
| a readiness peek | "not ready" |
| a cancel | removes nothing (a leak, never a double free) |
| a scheduler round | advances nothing and reports no progress |

**`with_poller` carries a second absence the others do not**: `Poller::new` can
be refused by the OS (descriptor exhaustion), and the slot holds an `Option` so a
refusal is the same `None` as missing storage. It is **not** a panic — an
`expect` here would abort a program across its `extern "C"` boundary, and the
whole reason this module hand-rolls its own primitives is to keep std's panic
machinery out of every binary.

### The absence that matters is an unwatched fd, and it is not silent

Nothing but readiness ever attempts a pending IO operation again — a round
touches what the event queue names and nothing else — so an operation whose fd no
queue watches is one no round can advance, and leaving it pending would park the
loop to its cap for the rest of the program with nothing to show.

`io_poller::arm` and `rearm` therefore answer `Armed::{Watching, Unwatched}`, and
every caller settles an `Unwatched` operation as a raise its awaiter receives:
`coro::register_io` / `register_io_eager` at registration, `advance_io_round`
when a re-arm is refused. A `bool` would not have carried the obligation; the
enum is what makes the failure a caller's problem rather than a diagnostic.

## Limits

- **One event loop per thread.** A `Future<T>` handle is consumed where its row
  lives; on any other thread the row is absent and the consume raises
  `IllegalStateException`. Sema refuses a `Future` as the result a task or
  coroutine hands back (E0729, `HirType::is_handle_portable`), so a handle
  cannot ride out of its thread on a result. A task the
  runtime distributes is the runtime's own move, not a program's: the handle
  stays on the carrier that minted it, a borrower posts the result there, and
  the frame that awaits it never sees the second thread.
- **A borrowed task that parks stays in the borrower's table.** Everything that
  can wake it — a timer, an armed fd, a handoff slot, a channel — was registered
  on the carrier it is running on, so that carrier is the one that can make it
  runnable again. It is not a limitation to lift: it names the carrier a fact
  belongs to. What keeps it from stranding the task is that **a wake carries** —
  the waiter names the inbox of the thread that parked it, and the primitive that
  fires posts the wake there (`thread::wake_task_homed` →
  `carrier::drain::wake_round`). A spawn from inside a task is distributed on the same
  mechanism, so a nested `spawn` runs on a peer and its `await` resolves across
  the pool.
- **The pool is sized from the machine** (`host/cpu_count.rs`). By default it
  is `cpus - 1`, where `cpus` is what the process's affinity mask allows where
  the platform reports one, clamped to between two and sixty-four.
  `AXLE_CARRIERS` overrides the default: any positive count is honoured, one
  included (the floor of two belongs to the default alone), and a count past
  sixty-four is clamped to it. The pool is built once, on the first spawn from
  a frame, and never resized. The count is not a knob a compiler phase can see:
  it is read once by `carrier_registry`'s boot, and no compiler phase names it.
- **A carrier's idle wait is one park, and a publish reaches it.**
  - `serve` runs the same full step (`run_step`) a booting carrier's frame
    drives, so a borrowed task parked on a dependency of the borrower's own
    table is re-tested by the borrower's own round.
  - Between steps it takes `park_idle`, the one idle park every thread takes:
    on its event queue when an fd is armed, else on its inbox (a handoff's
    kick, a lent task's result, a carried wake, a frame's release, a thread's
    end — and a publish). Around either, it marks the carrier as waiting for
    work after a last look at the injector (`park_for_work`).
  - A publish that picks it nudges the inbox, which ends either park — the
    reactor's through its notifier — so a distributed task starts without
    waiting out a tick.
  - Only a carrier parked on the offload pool's condvar is out of a publish's
    reach; it is not marked waiting, so no publish picks it.
  - A borrowed task parked on a dependency that settles without writing its
    table — an awaited `Timer`, an offload, a thread — is woken by the
    borrower's own round (`wake_due`), and the park's length is bounded by the
    nearest such deadline.
  - An offload finishing while the carrier parks on its event queue is the one
    wake that waits out the cap: the pool's condvar does not notify the queue,
    so the round that sees it is at most `MAX_PARK` away — the same reason
    `MAX_PARK` is a ceiling everywhere it appears.
- **The offload pool is elastic, and capped.** `OFFLOAD_POOL_SIZE` workers are
  kept for good; a job queued while none is idle starts one more, up to
  `OFFLOAD_POOL_MAX`, and a grown worker idle for `IDLE_RETIRE` leaves. A fixed
  pool is the wrong shape for what it runs — blocking calls of unbounded length,
  an `accept` with no client, a read from a peer that says nothing — because
  enough of them hold every worker, and the next call, however short, queues
  behind calls that may never return. A task's blocking foreign call shares the
  pool with the async offloads — one queue, one ceiling.
- **A worker's job is not bounded in time, so a blocking call can hold a worker
  for as long as the kernel takes.** An `accept` with no peer, a `recv` with
  nothing arrived: the worker is inside the syscall and nothing preempts it.
  Growth keeps the next call from queueing behind such calls until the cap; past
  `OFFLOAD_POOL_MAX` blocked calls, a later one — a socket read, a name lookup
  the async path offloads — queues behind them. The wait is bounded by the
  peer, never by the runtime, so a program that serves more concurrent blocking
  peers than the cap must give the connections a task each rather than a
  blocking call each.
- **The scheduler's secondary indices are over-complete, and there is no IO
  index** — both under `concurrency/task/table.rs` above.
- **A task that outgrows its reservation aborts, naming the task by its handle
  — every spawned task shares the name `task`, the spawn knowing an entry
  address and no source name — and the reservation's size.** The reservation is a `StackLayout`
  parameter and not a baked constant, so a program may size it; the default is
  a megabyte, the same order as a native thread's stack. The failure is a
  diagnostic rather than a write into the neighbouring stack. This is the
  ceiling a stackful task inherits from every OS thread — not one the runtime
  adds.

## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`memory.md`](memory.md) — `frame_pool`, which backs spawn-args and coroutine frames
- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md) — the arena the context carries on `ctx_extra`
- [`ffi-and-exceptions.md`](ffi-and-exceptions.md) — how a throwing machine's exception is stashed and re-raised
- [`../../concurrency/`](../../concurrency/) — the two-worlds model these implement

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Windows activation-context stack on a task | Swapped per task: each block owns a stack and the Windows arms exchange the thread's pointer with it. A task starts on an empty stack and does not inherit the context active on its carrier. Both a cancelled block's teardown and a finished task's `into_stack` hand the frames and the loader's cached blocks to `RtlFreeActivationContextStack`, resolved from `ntdll` at the first stack that holds frames. | `concurrency/stack/switch/activation_stack.rs`, `activation_release.rs`. |
| A thread the runtime did not create that boots the pool | It becomes carrier 0. Its teardown retires its row and drops the results posted to it; borrowed tasks parked in its table go with the table, because a block that has run cannot migrate. | `carrier/registry.rs` (`boot`), with a re-homing step for parked borrowed tasks. |
| Blocking regular-file IO | No async verb exists for a file, which has no readiness to report. A blocking read or write holds its carrier and every task on it until the call returns. | A file door on `blocker::hand_off_blocking`, the route the socket natives already take. |
| Awaited recursion as an accept loop | Each open level keeps its coroutine frame live until its callee resolves, so an unbounded accept holds one frame per served connection. Coverage stops at `n = 50`. | An accept shape the coroutine machine expresses without recursion, admitted past E0721. |
| Owned `T[]` field of a coroutine frame | No release kind exists for it: `AsyncDropKind` names `String`, `Shared` and `Owned` only, so an array-typed frame field gets no descriptor entry. | `crates/0-base/axle_hir/src/program/model/async_drop.rs` (`AsyncDropKind`) and the frame stamp in `concurrency/async_lowering/frame.rs`. |
