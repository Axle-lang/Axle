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
| `mem/arena/` | `axle_arena_alloc_slow`, `axle_arena_mark`, `axle_arena_reset_to_mark` — bump + freelist, 64 KiB chunks. Split by responsibility: `mod.rs` the C surface, `state.rs` this thread's arena and the one borrow reaching it, `chunk.rs` the block, `bump.rs` the cursor, `finalizers.rs` the destructors a rewind runs first                                                                                                                                                                                                                                                                                                              |
| `mem/heap/memory.rs` | `__axle_runtime_huge_alloc`, `__axle_runtime_huge_calloc`, `__axle_runtime_huge_free` — THP-friendly ≥ 2 MiB alloc (Linux fast path: mmap naturally 2 MiB-aligned; slow path: over-alloc + trim)                                                                                                                                                                                        |
| `mem/shared/refcount.rs` | `axle_shared_alloc`, `axle_shared_free`, `axle_refcount_increment`, `axle_refcount_decrement`, `axle_shared_downgrade`, `axle_weak_decrement`, `axle_weak_upgrade` — 16-byte header (`strong : AtomicU32` \| `weak : AtomicU32` \| payload-size `u64`) preceding the user data; the `u32` counts keep the header 16-byte aligned at zero ABI cost (the `Weak` half is wired, Arc-style) |
| `concurrency/synchronized.rs` | `axle_mutex_lock`, `axle_mutex_unlock`, `axle_mutex_destroy` — re-entrant per-key mutex over a 16-shard registry, on the crate's own `concurrency/sync/`                                                                                                                                                                                                                                                                                                                             |
| `exception/` | `__axle_throw`, `axle_has_exception`, `axle_take_exception`, `axle_current_exception_class_id` (`slot.rs` — the thread-local `(payload, class_id)` pair the polling protocol reads); `axle_native_throw`, `axle_raise_timeout` (`native_throw.rs`); `axle_register_exception_class` and its bulk `axle_register_exception_classes` (`registry.rs`, a const-built `sync::RwLock`); `axle_unhandled_exception`, `axle_panic_msg`, `axle_panic_oob` (`panic.rs`); `axle_exception_free` (`free.rs`) |
| `concurrency/sync/` | *(no `#[no_mangle]`)* — `Mutex`, `RwLock`, `Condvar`, all `const`-constructible so a registry can be a `static` with no first-use gate; two `sys` seams (`SRWLOCK` + `CONDITION_VARIABLE` on Windows, `futex(2)` on unix). On top of them: `ReentrantMutex` (`reentrant.rs`, a raw lock whose `unlock` refuses a non-owner), an MPMC `channel` (`channel.rs`), and the crate's one thread identity (`thread_id.rs`). The module is `pub` because `axle_stdlib`'s natives take these too — a second lock implementation in the archive set is a second crate reaching `std` |
| `concurrency/thread/mod.rs` | `axle_thread_spawn`, `axle_thread_await`, `axle_spawn_args_alloc`, `axle_spawn_args_free`, `axle_task_is_alive` — i64-handle spawn/join over the per-thread task registry (`TASKS`, a `thread_local!` `LazySlot<TaskTable>`; the handle counter `NEXT_HANDLE` is the one process-global piece); composite args/results cross as boxed heap blocks |
| `concurrency/coro/` | `axle_coro_create`, `axle_coro_await`, `axle_timer_create`, `axle_future_is_done`, `axle_future_wait_for`, `axle_future_cancel`, `axle_join_begin`, `axle_join_step`, `axle_join_take_raw`, `axle_join_finish` — the coroutine world (`Future<T>`, `await`, `.timeout(ms)`, `await all`) over the same handle space |
| `ffi/marshal/` | *(no `#[no_mangle]`)* — pure Rust API: `StringStruct`, `AxleString`, `AxleException::raise` + named factories (`io_exception`, `file_not_found`, `parse_exception`, `index_out_of_bounds`, `no_such_element`), plus the string byte / length / concat / free helpers. The thread-local exception slot itself lives in `exception/slot.rs`. |
| `ffi/ffi.rs`   | `__axle_exit`, `__axle_sleep`, `__axle_now`, `axle_printf_s`/`d`/`ld`/`f`/`0` — process-global I/O + string formatting. `__axle_exit` leaves through `halt.rs`, which spells both early stops on libc so neither links `std`'s panic printer into every compiled program                                                                                                                                                  |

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
- **No `.unwrap()` / `.expect()`** outside test modules
- Allocators are thread-safe (per-thread arena cache + atomic-bumped global pool)
- Refcount header layout is **frozen** — changing it breaks every compiled Axle binary

## Pre-loaded `.axle` modules — `axle/`

Auto-imported via `prelude.toml`. Lazy-synthesized on first reference — user code does not need a `use`.

### `runtime/console` — typed stdio

`print` / `println` / `eprint` / `eprintln` are bare prelude vocabulary: a
call resolves straight to its `BuiltinId` (`axle_hir::builtins::BuiltinSpec::bare_prelude`)
with **no** `use` and **no** receiver — `println("hi")`, not `Console::println("hi")`.
`print` / `println` route through `axle_printf_*`; `eprint` / `eprintln` route through the
stderr-writing `axle_eprintf_*` twins (`hir_codegen::builtins::print::PrintStream`). Every
printable type (`string`, every int/float width, `bool`, `char`, a nullable) is handled by
the one typed-variadic dispatch — no per-type overload.

`class Console` (stateless, `handle : i64` is the §2.2 layout marker, ignored) still exposes
`Console::print` / `Console::println` (the same `BuiltinId` dispatch, reached through the
static-facade mechanism that also serves `Math`, `System`, `Random`, `Async`,
`ProcessBuilder`, `Process`, and the primitive-conversion facades `I32` / `I64` / `F64` /
`Bool`) plus `Console::error` / `Console::errorln` / `Console::flush`, each a genuine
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
| `trait Closeable`               | Marker for resources owning a releasable handle. `close()` is idempotent. Implementers: `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `UnboundedChannel`, `BoundedChannel`, `Socket`, `ServerSocket`, `Process`, `Pattern`. `trait Channel extends Closeable` lifts the contract to every channel kind. |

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

No third-party async runtime: the crate runs two concurrency worlds of its own,
real OS threads (`concurrency/thread/mod.rs`) and a cooperative per-thread coroutine
loop (`concurrency/coro/`, `coro_round`, `coro_scheduler`, `io_poller`). No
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
- `.claude/docs/memory/runtime/` — allocator routing + destructors
- `.claude/docs/memory/tiers/` — per-tier behaviour
- `.claude/docs/codegen/runtime-interface/runtime-calls.md` — how codegen emits calls
- `axle_common::abi` — canonical symbol names
