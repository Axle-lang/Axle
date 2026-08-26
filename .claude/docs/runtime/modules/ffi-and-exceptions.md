# FFI, marshalling, and exception dispatch

The C-ABI surface: how a `string` and an exception cross the boundary, the
filesystem shims, class-table exception dispatch, and the diagnostic primitives
every `extern "C"` entry point relies on.

## `ffi/ffi.rs`, `ffi/marshal/` — the C calling convention and string layout

C calling convention helpers and type conversion:

| Component | Role |
|---|---|
| Portable `axle_libc_std{out,err,in}` shims | Standard stream access across platforms |
| `axle_printf_*` / `axle_eprintf_*` | Typed one-argument printf wrappers, stdout and stderr, mirrored entry for entry (`_0` / `_s` / `_d` / `_ld` / `_lu` / `_f`); the lowering target of the `print` / `println` / `eprint` / `eprintln` builtins |
| `AxleString` / `AxleException` | Type conversion for FFI boundary |

The printf wrappers exist because `@link_name` cannot bind the C variadic
`printf` from Axle: one extern per declared signature, and LLVM auto-renames
duplicates of the same C symbol so the linker loses them. Each wrapper is a
one-liner over libc with a fixed argument shape, and the family is what makes
the variadic boundary well-defined — see
[`../console.md`](../console.md).

**String layout**: Every runtime-produced string goes through `marshal::alloc_string`, which writes the length-prefixed `[ i64 len | bytes | NUL ]` format.

| Operation | Via | Complexity |
|---|---|---|
| Get byte length | `marshal::string_len::axle_string_byte_len` | O(1) header read |
| Get byte at index | `marshal::byte_at::axle_string_byte_at` | Bounds-checked |
| Get char count | `marshal::char_count::axle_string_char_count_prefix` | UTF-8 scan from header |
| Free | `axle_string_free(ptr - STRING_HEADER_SIZE)` | Releases libc base |

See [`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md) §"String representation".

## `ffi/fs_shims.rs` — filesystem

Cross-platform filesystem shims behind the pure-Axle `Path` (`std/io/path`).

| Symbol | Returns | Notes |
|---|---|---|
| `axle_rt_path_kind` | 0/1/2 (nothing/file/dir) | Symlinks followed |
| `axle_rt_path_mtime_ms` | Epoch ms or −1 | File modification time |
| `axle_rt_mkdir` / `axle_rt_mkdirs` | Status | Create single or recursive |
| `axle_rt_remove_recursive` | 0 (success) or −1 | Recursive delete |
| `axle_rt_getcwd` / `axle_rt_exe_path` | Bytes written or −1 | Out-buffer pair, no NUL |

Paths cross the boundary as NUL-terminated `i8*`. Bound Axle-side exactly once in `axle_stdlib/axle/ffi/runtime.axle`.

## `exception/` — class-table dispatch

Class-table dispatch infrastructure:

| Symbol | Role |
|---|---|
| `axle_native_throw` | Throw from user code (dispatch by class vtable) |
| `axle_unhandled_exception` | Unhandled exception (call `arena_free_all` before exit) |

**Trap helpers** (codegen-emitted, exit instead of unwind):

| Helper | Emitted for | Argument | Role |
|---|---|---|---|
| `axle_panic_msg(msg)` | Size/overflow/divide-by-zero guards | Static NUL-terminated string | Print message and exit(1) |
| `axle_panic_oob(index, len)` | Bounds guards on static arrays | Index and length | Print "index out of bounds" and exit(1) |

## `axle_native_lang` — extern "C" class shims

Source: `crates/4-runtime/axle_runtime/native/lang.rs`.

Native shims behind the `Object` / `Exception` user-facing classes. `Console` has no native module — its `static fn`s lower to libc (`puts` / `fputs` / `fflush`) directly. The typed print path is separate: the `print` / `println` / `eprint` / `eprintln` builtins lower onto the `axle_printf_*` / `axle_eprintf_*` families in `ffi/ffi.rs` ([`../console.md`](../console.md)).

## `diag.rs` — diagnostics at the C-ABI boundary

Shared runtime-diagnostic primitives for `extern "C"` entry points: `diag_eprint` (a best-effort stderr write that never panics or unwinds across the C-ABI boundary) and `abort_with_diag` (that write followed by an unconditional `process::abort`) — the shape for an unrecoverable failure reached off a C-ABI entry point (CONV-023).

## Limits

- **A panic must never unwind across the C-ABI boundary.** That is why the
  unrecoverable shape is `abort_with_diag` (write, then `process::abort`) rather
  than a `panic!` — CONV-023.
- **Paths cross as NUL-terminated `i8*`.** A path containing an interior NUL is
  truncated at it, and no shim reports that as an error.
- **The out-buffer pair reports length, not content.** `axle_rt_getcwd` /
  `axle_rt_exe_path` return the byte length written or −1, and write no NUL; the
  caller sizes the buffer.

## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`memory.md`](memory.md) — `string_cache`, the allocator behind every string buffer
- [`concurrency.md`](concurrency.md) — threads, tasks, the event loop
- [`../lang.md`](../lang.md) — the `Object` / `Exception` / `Closeable` root types
- [`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md) — the string representation
