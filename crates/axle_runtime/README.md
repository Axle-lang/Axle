# axle_runtime

**Layer L3** — Pre-loaded runtime, shipped as both a Rust static lib **and** two `.axle` modules.

```
crates/axle_runtime/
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
| `arena.rs`     | `axle_arena_alloc_slow`, `axle_arena_mark`, `axle_arena_reset_to_mark` — bump + freelist, 64 KiB chunks                                                                                                                                                                                                                                                                                                              |
| `memory.rs`    | `__axle_runtime_huge_alloc`, `__axle_runtime_huge_calloc`, `__axle_runtime_huge_free` — THP-friendly ≥ 2 MiB alloc (Linux fast path: mmap naturally 2 MiB-aligned; slow path: over-alloc + trim)                                                                                                                                                                                        |
| `refcount.rs`  | `axle_shared_alloc`, `axle_shared_free`, `axle_refcount_increment`, `axle_refcount_decrement`, `axle_shared_downgrade`, `axle_weak_decrement`, `axle_weak_upgrade` — 16-byte header (`strong : AtomicU32` \| `weak : AtomicU32` \| payload-size `u64`) preceding the user data; the `u32` counts keep the header 16-byte aligned at zero ABI cost (the `Weak` half is wired, Arc-style) |
| `mutex.rs`     | `axle_mutex_lock`, `axle_mutex_unlock` — parking_lot-backed                                                                                                                                                                                                                                                                                                                             |
| `exception.rs` | `__axle_throw`, `axle_native_throw`, `axle_current_exception`, `axle_take_exception`, `axle_clear_exception`, `axle_has_exception`, `axle_current_exception_class_id`, `axle_register_exception_class`, `axle_unhandled_exception`, `axle_panic_msg` — polling-MVP flow + class registry (parking_lot::Mutex)                                                                           |
| `thread.rs`    | `axle_thread_spawn`, `axle_thread_await`, `axle_spawn_args_alloc`, `axle_spawn_args_free`, `axle_task_is_alive` — i64-handle spawn/await over the task registry; composite args/results cross as boxed heap blocks                                                                                                                                                                      |
| `marshal.rs`   | *(no `#[no_mangle]`)* — pure Rust API: `StringStruct`, `AxleString`, `AxleException::raise` + named factories (`io_exception`, `file_not_found`, `parse_exception`, `index_out_of_bounds`, `no_such_element`). TLS exception slot lives here.                                                                                                                                           |
| `ffi.rs`       | `__axle_exit`, `__axle_sleep`, `__axle_now`, `axle_printf_s`/`d`/`ld`/`f`/`0`, `axle_string_concat`, `axle_i64_to_string`, `axle_f64_to_string`, `axle_bool_to_string`, `axle_char_to_string` — process-global I/O + string formatting                                                                                                                                                  |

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

⚠ `Console.println(boolean)` prints `-1` for `true` (codegen bool→i32 sign-extension). Use `printlnBool` until fixed.

### `runtime/lang` — root types

Roots of the exception cascade. **Field inheritance is wired**: an exception inherits its base's fields and prepends
them to its own, so every exception gets `message` from `Exception` — `e.message` resolves in `catch` blocks (a `code`
is a user-declared field, not a base concept). **Subclass `catch` dispatch is wired** — the subclass-id closure sema
stamps lets `catch e : Exception` catch every subclass. **Constructor inheritance** is not wired.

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

- `crates/axle_runtime/axle/` — the `runtime/console` + `runtime/lang` surface (source of truth)
- `.claude/docs/memory/runtime/` — allocator routing + destructors
- `.claude/docs/memory/tiers/` — per-tier behaviour
- `.claude/docs/codegen/runtime-trait/runtime-calls.md` — how codegen emits calls
- `axle_common::abi` — canonical symbol names
