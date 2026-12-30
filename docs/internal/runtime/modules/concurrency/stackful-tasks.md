# Concurrency — the stackful task substrate

**What.** How a task owns a reserved stack, is switched to and from by hand,
grows under the OS, reports a fault, and which state travels with it at the switch.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/stack/` (reservation,
growth, the pool, the four switch arms under `switch/`) and
`concurrency/task/` (the task control block and the one-binding rule).

The substrate carries no policy: it reserves a stack, lays a resume frame,
classifies a fault and places two contexts into each other. Which task runs next
is the carrier's, see [`carrier-loop.md`](carrier-loop.md).

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/concurrency/`) | Entry point |
|---|---|---|
| Reserve and lay a stack | `stack/block.rs` | `StackLayout::DEFAULT`, `Stack::prepare_resume` |
| The switch itself | `stack/switch/` | `axle_task_switch`, `TaskContext` |
| Recycle a stack | `stack/pool.rs` | `CACHE_CAP`, `OVERFLOW_CAP` |
| Classify a stack fault | `stack/grow.rs` | `FaultClass` |
| State that travels with a context | `task/context_state.rs` | `ContextState::trade` |
| Switch in, switch back | `carrier/step.rs`, `task/side.rs` | `switch_in`, `hand_state_back` |

```text
reservation (one megabyte)
┌──────────────────────────────┐ high address
│ resume frame: entry, argument│
│ committed top (16 KiB)       │ ◄─ grows downwards, page by page
├──────────────────────────────┤ stack_limit
│ uncommitted gap              │    fault here: Grows
├──────────────────────────────┤
│ terminal guard page          │    fault here or below: Exhausted
└──────────────────────────────┘ stack_reservation
```

## On this page

- [`concurrency/stack/` + `concurrency/task/` — the stackful substrate](#concurrencystack--concurrencytask--the-stackful-substrate)
  - [Two primitives, and the split is load-bearing](#two-primitives-and-the-split-is-load-bearing)
  - [`CONTEXT_WORDS` is per-arm, and is not a number anyone may assume](#context_words-is-per-arm-and-is-not-a-number-anyone-may-assume)
  - [The context is six words, and the last four are the reason](#the-context-is-six-words-and-the-last-four-are-the-reason)
  - [The arena rides on `ctx_extra`](#the-arena-rides-on-ctx_extra)
  - [Growth belongs to the OS](#growth-belongs-to-the-os)
  - [A fresh task is reached by the ordinary switch](#a-fresh-task-is-reached-by-the-ordinary-switch)
  - [One binding, from the thread's own frame](#one-binding-from-the-threads-own-frame)
  - [The cfg seams](#the-cfg-seams)
  - [What the switch does not carry](#what-the-switch-does-not-carry)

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

**The round-trip test.** Four arms held together only by a shared shape are four chances to be wrong about the one part of an ABI that never changes, so the test is written before anything depends on the switch. It loads a recognisable value into every callee-saved register the arm names, suspends, resumes, and fails on the bitmask of whatever came back changed.

A typo caught here costs a test rather than a wrong answer in a program that never mentions a task.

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

**The extent is stored, not passed as a parameter.** A parameter could carry only the *target's* extent, and the *source's* is the one that must not be lost: it exists, at that instant, solely in the live platform state (the TEB's `StackBase`, `StackLimit` and `DeallocationStack` on Windows), it is readable and not passable, and one left stale is a stack the memory manager grows against the wrong bounds.

So the switch records the extent it is leaving before it writes the one it is entering, and `TaskControlBlock::into_stack` reads back the limit the platform moved while the task grew. Only the Windows arms consume the last four words; on unix the platform already knows, and the unix arms leave them unread.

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
is in [`../../../memory/tiers/arena.md`](../../../memory/tiers/arena.md).

### Growth belongs to the OS

A stack reserves a megabyte of address space (`StackLayout::DEFAULT`), commits the top 16 KiB of it, and leaves the bottom page of the reservation uncommitted for good.

On Windows the page below the commit is a `PAGE_GUARD` page and the memory manager grows the stack itself, exactly as it grows a fiber's, against the TEB extent the switch keeps current; a thread's `SetThreadStackGuarantee` leaves the room its handler needs. On unix the runtime's handler commits.

Recycling a stack through the pool decommits what the task grew and re-arms the guard, so a pooled stack starts every task at its initial commit.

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
[`../../../codegen/optimization/attrs-fn.md`](../../../codegen/optimization/attrs-fn.md)).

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

A thread binds one task at a time, and always from its own frame. Every loop that switches a task in runs on a thread's stack: a wait reached on a task's stack parks the task rather than driving (`carrier::drive::wait_consumed`, `wait::wait_until`), and `carrier::step::run_one_task` aborts, naming the task, if it is ever entered with a task bound.

So the window on either side of the switch — the save half pushing, the carrier's code after the restore — runs on the carrier's own thread stack while the binding names the task. A fault there is judged against the task's reservation, found foreign, and answered `Unhandled`, which is the right answer: a thread's stack is the platform's to grow and to report.

The task's own pushes, on its side of the switch, land on the stack the binding names.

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
  no field destructor; on Windows it calls `activation.release()` itself, so the
  loader's frames and the cached blocks reach the same release routine. The
  finishing-task test in `stack/switch/tests/mod.rs` asserts that handover.

  The guarding tests are in `stack/switch/tests/` (the switch, `enter`, the
  two-task interleave, the offset, and the release of a cancelled task's frames,
  with one `arm_<arch>_<family>.rs` of register probes per ABI) and `task/tcb.rs`
  (`prepare` names the block's own stack).



## See also

- [`carrier-loop.md`](carrier-loop.md): the step that drives this substrate.
- [`waits-and-parking.md`](waits-and-parking.md): `park_on`, `park_until` and the other routes that leave a task's stack.
- [`../../../memory/tiers/arena.md`](../../../memory/tiers/arena.md): the arena the context carries on `ctx_extra`.
- [`../concurrency.md`](../concurrency.md): the index.
