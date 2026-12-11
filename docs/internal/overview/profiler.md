# Profiling a program — the instrumented call tree

**What.** `axle profile` builds a program, runs it, and reports where its time
and its memory went, per call path. **Why.** A sampler needs symbols, and an
optimised Axle binary has few: the optimiser folds most functions into their
callers and the compiler emits no DWARF. The compiler, however, knows every
function's name before the optimiser touches anything, so the profiler is built
from that knowledge. **How.** Codegen emits an entry and an exit call into every
function of a profiling build, the runtime keeps one calling-context tree per
thread, and the driver joins the tree the run wrote with the name table the build
wrote.

A second mode, `--sample`, asks the operating system to sample instead. It is the
secondary path and is covered at the end.

## One run, end to end

```text
axle profile prog.axle
  │  axle_cli  commands/profile.rs        ProfileRequest → ProfileSpec
  ▼
axle_bench::profile_program               one scratch directory per run
  │  profile/compile.rs                   axle build -O<n> --profile-hooks
  │     AXLE_DEBUG_INFO=1                 symbols kept, this build only
  ▼
axle build --profile-hooks
  │  axle_codegen  prof_hooks.rs          __axle_prof_enter / __axle_prof_exit
  │  axle_cli      profile_map.rs         <binary>.axlemap: id → name, file, line
  ▼
binary (hooked) ── run under profile/supervise.rs, deadline + Ctrl-C
  │  axle_runtime  profile/               per-thread tree, written at exit
  ▼
AXLE_PROFILE_OUT file  ("# axle-profile 1", one `node` line per call path)
  │  axle_cli  profile_dump.rs            join with the .axlemap, fold, rank
  ▼
report on stdout  +  <name>.cpu.svg  +  <name>.ram.svg
```

Three artefacts cross a boundary, and each has one writer and one reader:

| Artefact | Writer | Reader | Shared definition |
|---|---|---|---|
| the hooked binary | `axle build --profile-hooks` | the supervisor | `Profiling` in `crates/3-codegen/axle_codegen/src/compiler/intent.rs` |
| `<binary>.axlemap` (function table) | `profile_map::write`, from the driver | `profile_map::read` | none: the header line is private to `crates/6-tools/axle_cli/src/profile_map.rs` |
| the dump (`AXLE_PROFILE_OUT`) | the runtime, at exit | `profile_dump::read` | the whole line — header, `node` keyword, column order, writer and reader — in `axle_common::abi::profile_format`; the env name, in `axle_common::abi::runtime_env` |

## Compiler side: the hooks

`crates/3-codegen/axle_codegen_lowering/src/functions/prof_hooks.rs` emits
`__axle_prof_enter(fn_id)` at the top of the entry block, after the parameters are
bound, and `__axle_prof_exit(depth)` on the clean-exit chain, after the cleanups
and the arena rewind — both are the function's cost, and an earlier hook would
credit them to the caller. The function id is `HirFunction::id`, widened to an
`i64`.

**Emitted before the optimiser, which is the whole point.** An inlined body keeps
the calls that were emitted into it, and they still say which function they came
from. That is why the call tree names frames a symbol table cannot, and why the
result moves with `-O`: an inlined function no longer costs a call, so its share
lands where the work ended up.

**The depth token.** `enter` answers the shadow-stack depth to return to, and
`exit` is handed it back. A plain push and pop would do if every entry had a
matching exit, and it does not: an exception leaves a function through the unwind
path, which runs no exit hook. Handing back a depth lets the next enclosing exit
repair the stack. The token lives in an entry-block `alloca` so `mem2reg` sinks it
to a register.

**The catch.** A handler takes control with the thrower's frame still on the shadow
stack, since its exit hook never ran. The start of every `try`'s dispatch chain
calls `__axle_prof_catch(depth)`, which pops what the exception abandoned and keeps
the catching function's own frame: what the function calls from there on is recorded
under it, and the thrower keeps the time it spent. The repair is not left to the
next clean exit, which is too late for the calls in between.

**The flag.** `--profile-hooks` is hidden and set by `axle profile` on the
throwaway build. It is a flag, not an environment variable, so the build cache
keys on it like everything else that changes the emitted code. It **implies the
allocator redirect** of `--alloc-stats` (`Compiler::alloc_stats` answers true for
a profiling build): the memory half of a profile is read off the same stand-in
allocators, which charge each block to the call path that asked for it. When both
are on, the profile's report supersedes the tally, so a run prints one reading and
not two.

**`Shared<T>` blocks are charged too.** They come from the runtime's own block
cache (`mem/recycle/shared_cache.rs`), which no module-level redirect reaches, so
the cache reports each block it hands out and takes back through
`shared_block_trace` (`trace_shared_block` / `untrace_shared_block`). The first
`__axle_prof_enter` installs the recorder, `alloc_track::record_shared_block`, in
the slot that door reads. The hooks live in `crates/4-runtime/axle_runtime/src/profile/entry.rs`, a module of their
own above the profiler and the tracker: the tracker charges the profiler's call
paths, so the profiler does not name the tracker to arm it. An object kept alive by a count that never returns
to zero then reads as memory still held by the path that ran its `share new`,
instead of as memory nobody holds. Outside a profile nothing is installed: the cache
does one relaxed load, and the address tracker is not linked from the `Shared<T>`
path. The `--alloc-stats` tally never counts these blocks.

**Read "still held at exit" off a run that reached its exit.** The deadline
(`--timeout`, 30 s by default) stops a program mid-run, and everything alive at that
moment is reported as held: a long load reads as a leak. Raise the deadline until
the run ends by itself before reading the column as a leak.

**The function table.** Codegen has the ids and not the source locations; the
driver has both. So `axle_cli` writes `<binary>.axlemap` — one `id \t name \t file
\t line` row per function — beside the artefact it just linked. A sidecar and not a
section of the binary, so the binary a release ships is byte-for-byte the one it
would have shipped.

## Runtime side: one tree per thread

Everything lives in `crates/4-runtime/axle_runtime/src/profile/`.

| File | Role |
|---|---|
| `entry.rs` | the three exported hooks (`profile_entry`, a top-level module); the first entry arms the shared-block recorder |
| `hooks.rs` | what the hooks run on the tree; `note_alloc` and `Charged::release`, which the allocation stand-ins call |
| `tree.rs` | `ThreadTree` (nodes, a `(parent, fn_id)` index, the live shadow stack), `Node`, `ContextFrames` |
| `registry.rs` | the process-wide table that owns every tree, the thread-local pointer to one's own, and the snapshot |
| `dump.rs` | the text format and its writer |
| `interrupt.rs` | how a run ends: `atexit`, and the writer thread that answers the platform's stop request |
| `stop_signal.rs` / `stop_event.rs` | the request itself: a `SIGINT` handler on unix, a named event on Windows |

A **node is a call path**, not a function: `render` called from `world` and
`render` called from `ui` are two nodes. Each carries `calls`, `self_ns` (time in
the node and not in anything it called: a frame's elapsed time minus the time its
callees took), `alloc_bytes`, `live_bytes` and `peak_live`.

**Allocation accounting follows the block.** `note_alloc` charges the path that is
executing and hands back a `Charged` (tree, node). A free, on whichever thread it
happens, credits that node and not the freeing path: charging the free to where it
happens would make long-lived allocations look like leaks in whichever function
released something else. An allocation made before any instrumented function ran
has no path and is dropped.

**Trees are leaked on purpose.** The registry owns each tree as a `&'static`, so a
thread that ends leaves its measurements for the dump, and the thread-local holds
a bare pointer with no drop glue. A thread-local with drop glue would emit a TLS
teardown callback, the linker would keep it as a root, and the root reaches
`std`'s panic and backtrace machinery into every program. The same constraint
explains why this module uses the runtime's own `os_thread`, `os_time` and
`os_env` seams, and its own Fx hasher: a staticlib fuses its units into one object,
so a `std` symbol named here is linked into a program whose `main` is `return 0`
(see [`../runtime/README.md`](../runtime/README.md), "No `std` entry point in the
leaf").

**Tasks swap stacks.** A thread's tree is shared by every context it runs, but the
shadow stack is not: interleaved tasks on one stack would have one task's exit
unwind another's frames. The context switch trades the stack
(`swap_frames`, called from `concurrency/task/context_state.rs`).

**Open frames are closed at the snapshot.** A program stopped by its deadline has
its whole stack live and no exit hook has run; the snapshot pops every frame at
the instant it is taken, or the profile would show nothing taking any time.

### The dump

```text
# axle-profile 1
node 12;7;3 1200 5000000 4096 2048 4096
#    path   calls self_ns alloc live  peak
```

One line is written by `profile_format::write_node` and read by `read_node`, so a
column cannot move on one side alone, and a row one column short is refused rather
than guessed at.

The path is function ids, outermost first, because the runtime has no name table
and putting one in the binary is what this design avoids. The destination comes
from `AXLE_PROFILE_OUT`, defaulting to `axle-profile.txt`, and is resolved once,
single-threaded, on the first hook call. Every write failure is silent: the dump
is written from an `atexit` hook and a signal-driven thread, where the program is
leaving and a diagnostic would replace the exit status.

The file is opened without following a symbolic link at its name and without
inheritance by a child, and is created readable by its owner alone. `axle
profile` gives the instrumented run a directory it created exclusively (owner-only
on Unix) and removes it afterwards, so the name the program writes to is not one
a neighbour could guess in the shared temp directory.

### How a run ends

| Ending | Unix | Windows |
|---|---|---|
| `main` returns, or `__axle_exit` | `atexit` writes the dump | `atexit` writes the dump |
| `--timeout` | supervisor sends `SIGINT` to the group, then `SIGKILL` after a grace period; the writer thread sees the flag, writes, `_exit(130)` | supervisor sets a named event (`AXLE_PROFILE_STOP`), then `TerminateProcess` after the same grace period; the writer thread blocked on the event writes, `_exit(130)` |
| Ctrl-C | same as the timeout | the supervisor's console handler catches it and sets the event; the child ignores Ctrl-C once it holds the event |

The `SIGINT` handler sets one atomic and nothing else: writing the dump allocates,
and a signal landing inside `malloc` would deadlock on the allocator's own lock.
A dedicated thread polls the flag on unix and blocks on the event on Windows, which costs nothing until it is signalled. The event is the one stop request there: the process is outside the supervisor's console group, so there is no signal to send, and `TerminateProcess` skips every exit hook. On Windows the link line must not pass
`/ENTRY:main`, or the CRT's startup is skipped and `atexit` never runs
([`../codegen/binary/linker.md`](../codegen/binary/linker.md)).

## Driver side: supervising, reading, reporting

**Supervising** (`crates/6-tools/axle_bench/src/profile/supervise.rs`). The child
inherits the terminal and is polled, never waited on: a game opens a window and
does not finish. The deadline and Ctrl-C end the run the same way, and the
profiler itself catches the interrupt so it still writes the report.
`Ended::{Exited, TimedOut, Interrupted}` says which. User and system CPU time and
peak resident set come from the OS (`wait4` on unix, `GetProcessTimes` and
`GetProcessMemoryInfo` on Windows).

**Reading** (`crates/6-tools/axle_cli/src/profile_dump.rs`). A `Measure` picks the
column a fold reads: `SelfTime` for the CPU graph, `PeakLive` for the RAM graph.
The ordering for memory is the high-water mark and not what is held at exit,
because a site that allocates and frees in a loop ends at zero and still sets the
footprint; "still held" is printed beside it, and a site whose peak equals what it
holds is a leak. `top` sums per **function** and the flamegraph keeps the paths:
a list that repeated `malloc` under nine callers would bury the answer.

**Reporting** (`crates/6-tools/axle_cli/src/commands/profile.rs`). It always
returns and always reports something: wall clock, CPU split and peak resident set
are answerable anywhere, and a missing section says in one line why.

## Sampling mode (`--sample`)

| | Linux | Windows | other |
|---|---|---|---|
| backend | `perf record` + `perf script` (`profile/linux.rs`) | `blondie` ETW kernel session (`profile/windows.rs`) | none: `profile_program` returns an error |
| refused when | `perf_event_paranoid` above 2, or no `perf` | not elevated | n/a |
| refusal | the program still runs under the supervisor and the report carries timings and one line saying what to do | same | n/a |
| symbols | `.symtab` (kept via `AXLE_DEBUG_INFO`) | a sidecar PDB, with `_NT_SYMBOL_PATH` pre-seeded for system DLLs | n/a |

Only frames that still have a symbol appear, so at `-O2` and above samples land
in whatever survived inlining. Output is one flamegraph (`<name>.svg`) and the hot
list (`profile/hot.rs`), by self samples.

## What the report does not tell you

The numbers are exact about what the hooks and the stand-in allocators saw, and
[`Limits / Uncabled`](#limits--uncabled) below lists what they do not see. The
one reading to carry: **time is the instrumented program's, not the shipped
one's** — two clock reads and a lock per call — so the *shape* is real and the
absolute durations are not. Memory is the redirect's view: allocations that Rust
code makes inside the staticlib are not charged
([`introspection.md`](introspection.md), "What this does not cover").

## Agents: what `axle_mcp` offers and what it does not

`axle_mcp` has **no profiling tool**. Two things look like one and are not:

- `axle_trace` reports the compiler's own passes, in order, with their time and
  decisions. Its source is `axle_common::Profiler` (`--timings` / `--verbose`),
  the *compile-time* profiler. It says nothing about a program's run.
- `axle_run` executes a program under a hard timeout and returns its output and
  exit code; it builds without `--profile-hooks`.

An agent that wants to know where a program's time went today shells out to
`axle profile` and reads a terminal report written for a person. The report type
(`ProfileReport` in `crates/6-tools/axle_bench/src/profile/mod.rs`) is already
`Serialize`, but the CLI has no machine output, the supervisor lives in
`axle_bench` and the tree's folding in `axle_cli`, and `axle_mcp` links neither.

## Guards

| Guard | Holds |
|---|---|
| `crates/6-tools/axle_cli/tests/integration/profile_deadline.rs` | the command returns on its deadline for a program that never exits, and a call tree names a function (`hotLoop`) and its file, so a tree of `fn#7` frames fails |
| unit tests in `profile/mod.rs` and `profile/dump.rs` | each context keeps its own shadow stack across a switch; a free on another thread credits the allocating tree; a path refuses a chain that does not end |
| unit tests in `profile_dump.rs` and `profile_map.rs` | fold drops a zero-valued path, `top` sums per function, an unmapped id keeps its own frame, a malformed row costs one name |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An exception caught above the throwing frame | The callee's exit hook never ran; its frame stays on the shadow stack until an enclosing function exits cleanly, so calls made in between are parented under it. Read from the code, not reproduced. | A depth restore at the catch site in `axle_codegen_lowering/src/exceptions/`. |
| Frames of the standard library and of natives | Whether prebuilt stdlib bitcode carries the hooks is not established. Time inside a native Rust function is the caller's self time either way. | Confirm with `--emit=llvm` on a program calling `ArrayList.add`; hook the folded bitcode or document the boundary. |
| Allocations made inside the staticlib | Not charged: arena chunks, `Shared<T>` blocks, spawn argument blocks, coroutine frames, task stacks. "Where the memory went" is a floor. | The counter the measured build arms, shared with `--alloc-stats` ([`introspection.md`](introspection.md)). |
| A user `SIGINT` handler | `arm_once` installs the profiler's handler over it on unix. | Chain to the previous disposition. |
| `--sample` on Windows | `--frequency` is ignored and `--timeout` does not bound the run (`blondie` returns when the child exits). | A supervised ETW session. |
| `--sample` on other platforms | No profiler; `profile_program` returns an error. | A `perf`-like backend per platform. |
| Hardware counters (cache misses, branch mispredicts) | Not collected. | A `perf stat` wrapper beside the flamegraph harness. |
| Machine-readable profile | None on the CLI; none in `axle_mcp`. | One `Report` type projected by both façades. |
| Resumes of an `async fn` | Whether each resume of a suspended coroutine counts as one call is not established. | Read the async lowering's poll function against `emit_body`. |

## See also

- [`introspection.md`](introspection.md) — the decision journal, `axle_trace`, and
  `--alloc-stats`, whose redirect the memory half of a profile rides.
- [`../runtime/README.md`](../runtime/README.md) — the runtime's `profile/` module
  among the others, and why it names no `std`.
- [`../codegen/binary/linker.md`](../codegen/binary/linker.md) — `AXLE_DEBUG_INFO`
  and why no `/ENTRY:main`.
- [`docs/public/toolchain/cli.md`](../../public/toolchain/cli.md) — the
  user-facing `profile` reference.
