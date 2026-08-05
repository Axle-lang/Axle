# axle_runtime

**Layer L3** — Pre-loaded runtime, shipped as both a Rust static lib **and** two `.axle` modules.

```
crates/4-runtime/axle_runtime/
├── src/      # Rust runtime → libaxle_runtime.a (linked into every binary)
├── axle/     # Two .axle modules loaded BEFORE any std/* module
└── native/   # Rust shims backing the .axle native fns
```

The two `.axle` modules are loaded **before** any `std/*` so the exception
cascade in `std/lang.axle` can extend `Exception` from here.

## Rust runtime — `src/` (Axle ABI)

All symbols are `extern "C"` with stable names. Codegen calls them by name via `axle_common::abi::*` constants (never
hand-typed strings).

| Module         | `#[no_mangle]` symbols                                                                                                                                                                                                                                                                                                                                                                  |
|----------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `mem/arena.rs` | `axle_arena_alloc_slow`, `axle_arena_mark`, `axle_arena_reset_to_mark` — bump + freelist, 64 KiB chunks                                                                                                                                                                                                                                                                                                              |
| `mem/memory.rs` | `__axle_runtime_huge_alloc`, `__axle_runtime_huge_calloc`, `__axle_runtime_huge_free` — THP-friendly ≥ 2 MiB alloc (Linux fast path: mmap naturally 2 MiB-aligned; slow path: over-alloc + trim)                                                                                                                                                                                        |
| `mem/refcount.rs` | `axle_shared_alloc`, `axle_shared_free`, `axle_refcount_increment`, `axle_refcount_decrement`, `axle_shared_downgrade`, `axle_weak_decrement`, `axle_weak_upgrade` — 16-byte header (`strong : AtomicU32` \| `weak : AtomicU32` \| payload-size `u64`) preceding the user data; the `u32` counts keep the header 16-byte aligned at zero ABI cost (the `Weak` half is wired, Arc-style) |
| `concurrency/mutex.rs` | `axle_mutex_lock`, `axle_mutex_unlock` — parking_lot-backed                                                                                                                                                                                                                                                                                                                             |
| `exception/` | `__axle_throw`, `axle_has_exception`, `axle_take_exception`, `axle_current_exception_class_id` (`slot.rs` — the thread-local `(payload, class_id)` pair the polling protocol reads); `axle_native_throw`, `axle_raise_timeout` (`native_throw.rs`); `axle_register_exception_class` (`registry.rs`, parking_lot::Mutex); `axle_unhandled_exception`, `axle_panic_msg`, `axle_panic_oob` (`panic.rs`); `axle_exception_free` (`free.rs`) |
| `concurrency/thread.rs` | `axle_thread_spawn`, `axle_thread_await`, `axle_spawn_args_alloc`, `axle_spawn_args_free`, `axle_task_is_alive` — i64-handle spawn/await over the task registry; composite args/results cross as boxed heap blocks                                                                                                                                                                      |
| `ffi/marshal/` | *(no `#[no_mangle]`)* — pure Rust API: `StringStruct`, `AxleString`, `AxleException::raise` + named factories (`io_exception`, `file_not_found`, `parse_exception`, `index_out_of_bounds`, `no_such_element`), plus the string byte / length / concat / free helpers. The thread-local exception slot itself lives in `exception/slot.rs`. |
| `ffi/ffi.rs`   | `__axle_exit`, `__axle_sleep`, `__axle_now`, `axle_printf_s`/`d`/`ld`/`f`/`0` — process-global I/O + string formatting                                                                                                                                                  |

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

`class Console` (stateless, `handle : i64` is the §2.2 layout marker, ignored).
`Console.foo(args)` desugars to `(new Console()).foo(args)` via sema's static-style dispatch (the same facade mechanism
serves `Math`, `System`, `Random`, `Async`, `ProcessBuilder`, `Process`, and the primitive-conversion facades `I32` /
`I64` / `F64` / `Bool`).
Methods matching a `BuiltinId` (`print`, `println`) lower through codegen's typed-variadic path; others go through
regular FFI.

Surface: `print` / `println` / `printI32` / `printlnI32` / `printI64` / `printlnI64` / `printF64` / `printlnF64` /
`printBool` / `printlnBool` / `error` / `errorln` / `readLine` / `readI64` (`! ParseException`) / `flush`.

`Console.println(boolean)` renders `true` as `-1` (codegen bool→i32 sign-extension); use `printlnBool` for a boolean.

### `runtime/lang` — root types

Roots of the exception cascade. **Field inheritance**: an exception inherits its base's fields and prepends
them to its own, so every exception gets `message` from `Exception` — `e.message` resolves in `catch` blocks (a `code`
is a user-declared field, not a base concept). **Subclass `catch` dispatch** is supported — the subclass-id closure sema
stamps lets `catch e : Exception` catch every subclass. **Constructor inheritance** is not supported.

| Type                                | Role                                                                                                                                                                                                                                                                                                                                                                                                                        |
|-------------------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `class Object`                      | Root of every reference type. `handle : i32` is the layout marker (only root uses `i32`; every stdlib handle class uses `i64`).                                                                                                                                                                                                                                                                                             |
| `class Throwable`                   | Base of thrown values. Field: `message : string`.                                                                                                                                                                                                                                                                                                                                                                           |
| `class Exception extends Throwable` | Canonical base of every `exception`. Inherits `message` from `Throwable`; carries no `code` (an exception that needs one declares its own field).                                                                                                                                                                                                                                                                           |
| `class Error extends Throwable`     | Unrecoverable failure.                                                                                                                                                                                                                                                                                                                                                                                                      |
| `trait Closeable`               | Marker for resources owning a releasable handle. `close()` is idempotent. Implementers: `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`, `UnboundedChannel`, `BoundedChannel`, `Socket`, `ServerSocket`, `Process`, `Pattern`. `trait Channel extends Closeable` lifts the contract to every channel kind. |

## Build

```bash
cargo build -p axle_runtime --release
# produces target/release/libaxle_runtime.a (or .lib on Windows)
```

Linked by `axle_cli` into the final binary via `lld`. The `.axle` modules ship as bitcode embedded by `build.rs`.

## Dependencies

`libc`, `parking_lot`. No async runtime — concurrency is OS threads.

## See also

- `crates/4-runtime/axle_runtime/axle/` — the `runtime/console` + `runtime/lang` surface (source of truth)
- `.claude/docs/memory/runtime/` — allocator routing + destructors
- `.claude/docs/memory/tiers/` — per-tier behaviour
- `.claude/docs/codegen/runtime-interface/runtime-calls.md` — how codegen emits calls
- `axle_common::abi` — canonical symbol names
