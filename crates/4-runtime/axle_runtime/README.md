# axle_runtime

The runtime every compiled Axle program links, shipped as a Rust static library
**and** as two `.axle` modules.

```
crates/4-runtime/axle_runtime/
├── src/      # Rust runtime → libaxle_runtime.a (linked into every binary)
├── axle/     # Two .axle modules loaded BEFORE any std/* module
└── native/   # Rust shims backing the .axle native fns
```

The two `.axle` modules are loaded **before** any `std/*` so the exception
cascade in `axle_stdlib/axle/lang/lang.axle` can extend `Exception` from here.

## Rust runtime — `src/` (Axle ABI)

All symbols are `extern "C"` with stable names. Codegen calls them by name via `axle_common::abi::*` constants (never
hand-typed strings).

| Module         | `#[no_mangle]` symbols                                                                                                                                                                                                                                                                                                                                                                  |
|----------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `mem/arena/` | `axle_arena_alloc_slow`, `axle_arena_mark`, `axle_arena_reset_to_mark` — bump + freelist, 64 KiB chunks. Split by responsibility: `mod.rs` the C surface, `state.rs` this thread's arena and the one borrow reaching it, `chunk.rs` the block, `blob.rs` the block of one context's blob, `bump.rs` the cursor, `finalizers.rs` the destructors a rewind runs first                                                                                                                                                                                                                                                                                                              |
| `mem/heap/memory.rs` | `__axle_runtime_huge_alloc`, `__axle_runtime_huge_calloc`, `__axle_runtime_huge_free` — THP-friendly ≥ 2 MiB alloc (Linux fast path: mmap naturally 2 MiB-aligned; slow path: over-alloc + trim)                                                                                                                                                                                        |
| `mem/shared/refcount.rs` | `axle_shared_alloc`, `axle_shared_free`, `axle_refcount_increment`, `axle_refcount_decrement`, `axle_shared_downgrade`, `axle_weak_decrement`, `axle_weak_upgrade` — 16-byte header (`strong : AtomicU32` \| `weak : AtomicU32` \| payload-size `u64`) preceding the user data; the `u32` counts keep the header 16-byte aligned at zero ABI cost (the `Weak` half is wired, Arc-style) |
| `concurrency/synchronized.rs` + `synchronized/` | `axle_mutex_lock`, `axle_mutex_unlock`, `axle_mutex_destroy` — re-entrant per-key mutex over a 16-shard registry, on the crate's own `concurrency/sync/`                                                                                                                                                                                                                                                                                                                             |
| `exception/` | `__axle_throw`, `axle_has_exception`, `axle_take_exception`, `axle_current_exception_class_id` (`slot.rs` — the thread-local `(payload, class_id)` pair the polling protocol reads); `axle_native_throw`, `axle_raise_timeout` (`native_throw.rs`); `axle_register_exception_class` and its bulk `axle_register_exception_classes` (`registry.rs`, a const-built `sync::RwLock`); `axle_unhandled_exception`, `axle_panic_msg`, `axle_panic_oob` (`panic.rs`); `axle_exception_free` (`free.rs`); `stash.rs` holds `StashedException`, the capture a raise crosses contexts in (a machine to its awaiter, a task to its carrier, a borrowed task to its owner) |
| `concurrency/sync/` | *(no `#[no_mangle]`)* — `Mutex`, `RwLock`, `Condvar`, all `const`-constructible so a registry can be a `static` with no first-use gate; two `sys` seams (`sync/platform/` — `SRWLOCK` + `CONDITION_VARIABLE` on Windows, `futex(2)` on unix). On top of them, in `sync/primitives/`: a one-shot (`oneshot.rs`) an OS thread hands one value through under a deadline, and `PublishOnce` (`publish_once.rs`) — a `&'static T` built on first demand under a lock and read through a published pointer without it, the gate the carrier pool and the offload pool sit behind; and the crate's one thread identity (`platform/thread_id.rs`). They guard the runtime's own state; a wait a program makes is `concurrency/wait/`'s. The module is `pub` because `axle_stdlib`'s natives take these too — a second lock implementation in the archive set is a second crate reaching `std` |
| `concurrency/carrier/` | `axle_task_spawn` (`spawn.rs`), `axle_await`, `axle_coro_await`, `axle_coro_wait_for` (`drive.rs`) — the loop (`step.rs`), the inbox drains a step runs (`drain.rs`: the handoff settle and the carried wakes), and the entries a `spawn` / `await` lower to. Every consuming wait on a handle lives in `drive.rs`, because choosing between parking a task (`task/side.rs`) and driving the loop is the carrier's choice; what each verb asks of a handle stays the coroutine engine's (`coro/consume.rs`). `axle_task_spawn` files the task on this carrier or publishes it to the injector for a peer, and answers its handle (or raises `IllegalStateException` and answers `0` when the platform refuses the fault handler, the stack, or a stack too small for the first frame, or when the thread's task table is being destroyed); `axle_await` parks when it runs inside a task and drives the carrier's loop otherwise — no wait on a task's stack drives a loop. The stack itself is `concurrency/stack/` (`block.rs` the reserve/commit mapping, `pool.rs` the per-class cache and the thread-local slot every carrier takes stacks from and gives them back to, `grow.rs` the fault handler, `switch/` the four ABI arms and `switch/context.rs` the register record they share); `task/tcb.rs` is the control block and the binding the fault path reads, `task/fault.rs` answers the fault path for the running task and the task whose frame switched it in, `task/table.rs` is the registry (with `table_wake.rs`, the wakes a parked task is owed by a deadline, a timer, an offload or a thread, and `table_abandon.rs`, a task its awaiter stopped waiting for), `task/context_state.rs` the state a switch trades with a context. Beside the loop, `id.rs` is the leaf carrier id, `registry.rs` the pool of carriers (each with a phase — starting, waiting, busy, retired), `deference.rs` the rule by which one leaves a task to a less loaded peer, and `serve.rs` the loop a peer runs, handed to the registry by the first spawn |
| `concurrency/distribute/` | *(no `#[no_mangle]`)* — how a task that has not yet run crosses to another carrier: `injector/` (module `injector`) the queue a published block waits on for a peer, and the decisions taken over it (`route.rs`), `loan.rs` the marker row its owner keeps and the result the borrower posts home, `settle.rs` where a block goes when its task leaves its stack — a task that parked stays on the carrier it parked on, and only its result crosses |
| `concurrency/blocker/` | *(no `#[no_mangle]`)* — `hand_off_blocking` (`handoff.rs`), the door a blocking call is handed to the worker pool through: `pub` for `axle_stdlib`'s natives, value-typed in and out, answering `None` exactly when the caller's exception pair is armed (the closure raised, or its job panicked). Inside a task the task parks until the worker's kick settles its row; a frame with nothing else filed makes the call in place, and one with work filed drives its loop meanwhile. Nothing below the door names it |
| `concurrency/inbox/` | *(no `#[no_mangle]`)* — each carrier's inbox (module `inbox`): `mailbox.rs` the `CarrierInbox` queues and counters, `slot.rs` this thread's one inbox, `notifier_wait.rs` the waits on it, `messages.rs` what a peer posts beside a bare handle (`Loan`), `park.rs` the questions a thread asks of its own inbox and the parks a post ends. Below every module that posts to it or drains it: the drains are the carrier's (`carrier/drain.rs`), and a wake reaches a peer through the inbox its waiter names (`thread/wake.rs`) |
| `concurrency/resume_cells.rs` | *(no `#[no_mangle]`)* — `RESUMING` / `PARK_DEP`, the two per-thread cells a coroutine resume reads and a task switch trades, and the round's `CANCEL_REQUESTS` counter, in a leaf below both the coroutine engine and the task layer |
| `concurrency/channel/` | *(no `#[no_mangle]`)* — the channel a **task** waits on: `Channel` / `Received` / `SendOutcome`. A receive with nothing to take and a bounded send with no room are `wait::wait_until` over the channel's lock: a task parks on the channel's FIFO `WaitList`, a frame drives its loop. A send, a receive that makes room and `close` wake through `thread::wake_task_homed`. A wake makes a waiter ready and the value moves only at the returned `recv` |
| `concurrency/wait/` | *(no `#[no_mangle]`)* — the wait every blocking primitive is built on (`wait_until`, `Holder`) and the task-aware primitives on it: `TaskLock` (what `synchronized` and `ReentrantLock` are), `TaskRwLock`, `TaskSemaphore`, `TaskLatch`. Ownership is the task's, not the thread's |
| `concurrency/thread/` | `axle_thread_spawn` (`Thread::run`), `axle_thread_create` (`Thread::create`, filed unstarted), `axle_task_is_alive` (`os_pair.rs`) — i64-handle spawn of an OS thread; `axle_thread_await` and `start_created_thread` are `Thread.join` and `Thread.run`, reached from the stdlib's natives as Rust calls rather than by codegen; a join registers on the body's finish list and is woken by its end (`finish.rs`, module `thread_finish`, `ThreadHandle` — a module above `thread` and `task_table` that imports neither), so it never holds a carrier. `os_thread.rs` is the one seam to the platform's thread API and a leaf of the crate — it imports nothing from `wait`, `blocker`, the carrier modules, `task` or `handle_bind` — over the platform halves `os_sys_windows.rs` / `os_sys_unix.rs`. Composite args/results cross as boxed heap blocks (`axle_spawn_args_alloc` / `axle_spawn_args_free`, `concurrency/thread/spawn_args.rs`). `tasks.rs` owns the per-thread task registry (`TASKS`, a `thread_local!` `LazySlot<TaskTable>`). `task/handle_bind.rs` owns the process-global facts the per-thread tables cannot: the handle sequence — minted only by `mint_handle`, whose handles carry their owning carrier in their own bits — and the holder table of tasks running on loan (`carrier/registry.rs` is the third, the pool of carriers itself, written once at boot) |
| `concurrency/coro/` | `axle_coro_create`, `axle_timer_create`, `axle_coro_is_done`, `axle_coro_cancel`, `axle_join_begin`, `axle_join_step`, `axle_join_count`, `axle_join_results`, `axle_join_finish` — the coroutine engine (`await`, `.timeout(ms)`, `await all`) over the same handle space, one backing behind the one `axle_await` door; its own waits, `axle_coro_await` and `axle_coro_wait_for`, are `carrier/drive.rs`'s. `.timeout(ms)` waits on every `Future<T>` backing (a task parks on the handle and the deadline; an expired wait on a spawned task abandons the handle and the task runs on); only an OS-thread handle raises. `io_poller.rs` also exports `axle_io_release_socket` / `axle_io_abandon_socket`, the stdlib socket seam's way to the reactor registrations, whose cross-thread half is `io_abandon.rs` |
| `ffi/marshal/` | *(no `#[no_mangle]`)* — pure Rust API: `StringStruct`, `AxleString`, `AxleException::raise` + named factories (`io_exception`, `file_not_found`, `parse_exception`, `index_out_of_bounds`, `no_such_element`), plus the string byte / length / concat / free helpers. The thread-local exception slot itself lives in `exception/slot.rs`. |
| `ffi/os_time.rs`, `ffi/os_sleep.rs` | *(no `#[no_mangle]`)* — the wall clock and the monotonic clock (`os_time`), and the thread sleep (`os_sleep`, which takes the clock's unit conversions and is imported by none of them), each over its own `sys` block so `std`'s clock and sleep are never linked. Both modules are `pub`: `axle_stdlib`'s `std::sys` natives call `os_time::wall_clock_millis` / `monotonic_nanos` and `os_sleep::sleep_millis` |
| `ffi/win32.rs` | *(no `#[no_mangle]`, Windows only)* — the kernel32 calls more than one Windows seam names (`WaitForSingleObject`, `CloseHandle`, `GetStdHandle`, `WriteFile`, `INFINITE`, `WAIT_FAILED`, and the unbuffered stderr write the fault path takes), declared once so the thread, sleep, lock, diagnostic and filesystem seams cannot disagree on a signature |
| `ffi/ffi.rs`   | `__axle_exit`, `__axle_sleep` (parks the calling task on a timer; a plain frame sleeps its thread), `__axle_now`, `axle_printf_s`/`d`/`ld`/`f`/`0` — process-global I/O + string formatting. `__axle_exit` leaves through `halt.rs`, which spells both early stops on libc so neither links `std`'s panic printer into every compiled program                                                                                                                                                  |

`src/stress/` holds the concurrency stress fixtures — arena re-entrance, mutex
contention, the refcount drop race, the spawn/join race — compiled into the
test binary alone (`#[cfg(test)]`, wired through `stress/tests.rs`) and
`#[ignore]`d, each module header saying why; they run with
`cargo test -p axle_runtime --release -- --ignored`. They sit inside the crate
so every source the crate compiles is under its own directory, and each is named
`*_tests.rs` — the spelling `axle_internal_lint` reads as test code, so the
`std::thread` / `std::time` a fixture needs is not taken for a production edge.

### Build artefacts (Axle bitcode)

`build.rs` walks `axle/`, runs lex → parse → sema → codegen, mangles each symbol to `__axle_runtime_<module>_<name>`,
and emits into `$OUT_DIR`:

- `runtime.bc` — merged LLVM bitcode of `runtime/console` + `runtime/lang`
- `runtime_meta.bin` — bincode-serialised `StdlibMetadata` for these two modules

Exposed via `RUNTIME_BITCODE` + `RUNTIME_METADATA` from `src/lib.rs` (parallel to `axle_stdlib::STDLIB_BITCODE` /
`STDLIB_METADATA`). `axle_cli` links both blobs into every user binary.

### Invariants

- **No `panic!` across the FFI boundary** — every entry point returns success or raises an Axle exception via
  `__axle_throw` / `axle_native_throw`
- **No `.unwrap()`** outside test modules, and `.expect()` only where the
  message is the invariant that makes the panic unreachable
- Allocators are thread-safe (per-context arena cache + atomic-bumped global pool)
- Refcount header layout is **frozen** — changing it breaks every compiled Axle binary

## Pre-loaded `.axle` modules — `axle/`

Auto-imported via `prelude.toml`. Lazy-synthesized on first reference — user code does not need a `use`.

### `runtime/console` — typed stdio

`print` / `println` / `eprint` / `eprintln` are bare prelude vocabulary: a
call resolves straight to its `BuiltinId` (`axle_hir_core::tables::builtins::bare_prelude_id_for`)
with **no** `use` and **no** receiver — `println("hi")`, not `Console::println("hi")`.
`print` / `println` route through `axle_printf_*`; `eprint` / `eprintln` route through the
stderr-writing `axle_eprintf_*` twins (`axle_codegen_lowering::builtins::print::PrintStream`). Every
printable type (`string`, every int/float width, `bool`, `char`, a nullable) is handled by
the one typed-variadic dispatch — no per-type overload.

`class Console` (stateless, `handle : i64` is the layout marker, ignored) still exposes
`Console::print` / `Console::println` (the same `BuiltinId` dispatch, reached through the
`[builtin_classes]` mechanism that also serves `Random`, `Async`, `ProcessBuilder`,
`Process`, and the conversion facades `Float` / `Char`) plus `Console::error` / `Console::errorln` / `Console::flush`, each a genuine
`static fn` body over `libc_fputs` / `libc_fflush`. `println(true)` (bare or through
`Console`) renders `1` — a `bool` zero-extends to `i32` before the `%d`-typed wrapper
(`coerce_print_arg`); there is no dedicated boolean spelling.

### `runtime/lang` — root types

Roots of the exception cascade. **Field inheritance**: an exception inherits its base's fields and prepends
them to its own, so every exception gets `message` from `Exception` — `e.message` resolves in `catch` blocks (a `code`
is a user-declared field, not a base concept). **Subclass `catch` dispatch** is supported — the subclass-id closure sema
stamps lets `catch e : Exception` catch every subclass. **Constructor inheritance** is not supported.

| Type                                | Role                                                                                                                                                                                                                                                                                                                                                                                                                        |
|-------------------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `class Object`                      | Root of every reference type. `handle : i32` is the layout marker (only root uses `i32`; every stdlib handle class uses `i64`).                                                                                                                                                                                                                                                                                             |
| `exception Exception`               | Root of the throwable circuit, and the one declaration that derives nothing. Field: `message : string` (physical field 0 — the `ExceptionPayload` ABI). Methods: `constructor(m)`, `getMessage()`. An exception needing a code declares its own field; a code is not a base concept.                                                                                                                                          |
| `trait Closeable`               | Marker for resources owning a releasable handle. `close()` is idempotent. Implementers: `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `UnboundedChannel`, `BoundedChannel`, `Socket`, `SocketInputStream`, `SocketOutputStream`, `ServerSocket`, `Process`, `Pattern`. `trait Channel : Closeable` lifts the contract to every channel kind. |

## Build

```bash
cargo build -p axle_runtime --release
# produces target/release/libaxle_runtime.a (or .lib on Windows)
```

Linked by `axle_cli` into the final binary via `lld`. The `.axle` modules ship as bitcode embedded by `build.rs`.

## What it links, and what it refuses to

`libc`, plus two workspace crates that are pure data or a proc-macro:
`axle_common` for the ABI constants both sides of the throw lowering read, and
`axle_stdlib_macros` for the `#[axle_native]` shims. **Nothing else** — and the
list is short by construction, not by luck.

No third-party async runtime: the crate runs its concurrency of its own — a
per-carrier loop that switches into stackful tasks (`concurrency/carrier/`
over `concurrency/stack/`), the OS-thread pair (`concurrency/thread/`), and a
cooperative per-thread coroutine loop (`concurrency/coro/`, `coro_round`,
`coro_scheduler`, `io_poller`). No
locking crate either: `concurrency/sync/` builds the mutex, the reader/writer
lock and the condition variable directly on the platform's primitives, which is
what lets every registry here be a `static` with no first-use gate.

And no event-queue crate. `io_poller` reaches the OS queue across a C boundary,
by symbol, through [`axle_reactor`](../axle_reactor/) — which is the whole
reason that crate exists. `polling` pulls in `std`, and a `std` symbol left
undefined in this object drags the standard library's codegen unit into every
compiled Axle program, panic printer and symbol demangler included. Held that
way, this crate's object leaves **zero** `std` symbols undefined.

## See also

- `crates/4-runtime/axle_runtime/axle/` — the `runtime/console` + `runtime/lang` surface (source of truth)
- `docs/internal/memory/runtime/` — allocator routing + destructors
- `docs/internal/memory/tiers/` — per-tier behaviour
- `docs/internal/codegen/runtime-interface/runtime-calls.md` — how codegen emits calls
- `axle_common::abi` — canonical symbol names

## License

Part of the Axle Runtime Library: `AGPL-3.0-only WITH AdditionRef-Axle-Runtime-Exception`. A program the Axle compiler builds
may be released under any license; see
[`LICENSE-RUNTIME-EXCEPTION`](/LICENSE-RUNTIME-EXCEPTION).
