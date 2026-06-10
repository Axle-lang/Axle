# runtime — pre-loaded `.axle` modules

Two `.axle` modules loaded **before** any `std/*` so the exception cascade in `std/lang.axle` can extend `Exception` from here.

Source: `crates/axle_runtime/axle/`. Native shims: `crates/axle_runtime/native/`.

Both modules are auto-imported via `prelude.toml` — user code does not need a `use`.

## Modules

- [`console.md`](console.md) — `class Console` typed stdio
- [`lang.md`](lang.md) — root types (`Object` / `Throwable` / `Exception` / `Error` / `Closeable`)

## What `axle_runtime` ships (Rust side)

The `axle_runtime` crate produces `libaxle_runtime.a`, statically linked into every user binary by `axle_codegen::binary`. The Rust side is `.rs` files under `crates/axle_runtime/src/`, mostly one module per file plus the `exception/` and `simd_dispatch/` directories; the native class shims live under `crates/axle_runtime/native/`. Modules:

| Module | Role |
|---|---|
| `arena.rs` | Thread-local bump allocator (64 KiB chunks, free-list, ≥2 MiB big-alloc fallback). `axle_arena_allocate`, `axle_arena_reset`, `axle_arena_reset_to_mark`, `axle_arena_free_all`. OOM raises `IllegalStateException` and returns null instead of aborting. |
| `refcount.rs` | 16 B header `[strong: AtomicU32 \| weak: AtomicU32 \| size: u64]` (Arc/Weak model: strong drops the payload at 0, the block is freed when weak — which the strong refs hold one of — also reaches 0). `Acquire` fence on last drop; saturate-or-abort on overflow. Strong: `axle_shared_alloc` / `axle_refcount_increment` / `axle_refcount_decrement` / `axle_shared_free(ptr)` (reads the size back from the header so call sites don't thread it through). Weak: `axle_shared_downgrade` (weak++), `axle_weak_upgrade` (CAS strong iff non-zero → ptr or null), `axle_weak_decrement` (weak--, dealloc block at 0). OOM in `axle_shared_alloc` raises `IllegalStateException`. |
| `mutex.rs` | Re-entrant per-key mutex (`parking_lot::RawMutex` + owner-tid + reentries counter). `axle_mutex_lock` / `_unlock` / `_destroy`. |
| `thread.rs` | OS thread spawn/join API. |
| `exception/` | Class-table dispatch (`registry`, `slot`, `native_throw`, `panic`); `axle_native_throw`, `axle_unhandled_exception` (calls `arena_free_all` before exit). Two codegen-emitted trap helpers diverge by `std::process::exit(1)` instead of unwinding: `axle_panic_msg(msg)` prints a static NUL-terminated string (used for size/overflow/divide-by-zero guards), and `axle_panic_oob(index, len)` prints the offending index and length for a failed `arr[i]` bounds guard on a statically-sized array. |
| `memory.rs` | `__axle_runtime_huge_alloc` (Linux THP path) + `__axle_runtime_huge_calloc` with zero-fill honoured, paired with `__axle_runtime_huge_free`. |
| `fs_shims.rs` | Cross-platform filesystem shims behind the pure-Axle `Path` (`std/io/path`). Seven `extern "C"` symbols: `axle_rt_path_kind` (0/1/2 = nothing/file/dir, symlinks followed), `axle_rt_path_mtime_ms` (epoch ms or −1), `axle_rt_mkdir`, `axle_rt_mkdirs`, `axle_rt_remove_recursive` (0 = success), and the out-buffer pair `axle_rt_getcwd` / `axle_rt_exe_path` (byte length written or −1, no NUL). Paths cross the boundary as NUL-terminated `i8*`. Bound Axle-side exactly once, in `axle_stdlib/axle/ffi/runtime.axle`. |
| `ffi.rs`, `marshal.rs` | C calling convention helpers (portable `axle_libc_std{out,err,in}` shims), type conversion (`AxleString` / `AxleException`). Every runtime-produced `string` (concat, `int`/`float`/`bool`/`char` → string, native returns, exception messages) goes through one `marshal::alloc_string` that writes the length-prefixed `[ i64 len \| bytes \| NUL ]` layout; `axle_string_byte_len` reads the header (O(1) `length`/`byteAt`) and `axle_string_free` releases the libc base at `ptr - STRING_HEADER_SIZE`. See [`../codegen/types/type-mapping.md`](../codegen/types/type-mapping.md) §"String representation". |
| `axle_native_lang` (module over `native/lang.rs`) | Native shims behind the `Object` / `Exception` user-facing classes. `Console` has no native module — its `static fn`s lower to libc (`puts` / `fputs` / `fflush`) directly. |
| `simd_dispatch/` | Cross-platform CPU multi-versioning for `FMA` + horizontal reductions (`Sum` / `Max` / `Min`) on the four float shapes (`f32x4`, `f32x8`, `f64x2`, `f64x4`). `__axle_simd_init` probes `cpuid` (x86_64) or hard-codes the baseline (other arches), stores the best kernel per shape in a `static AtomicPtr<()>` with `Ordering::Release`, and each `__axle_simd_fma_*` / `__axle_simd_reduce_*_*` trampoline does one `Relaxed` load + indirect call. Codegen emits the init call from generated `main` only when `HirProgram::uses_simd` is `true`. |

Two embedded blobs:
- `RUNTIME_BITCODE` — `include_bytes!` of the bitcode compiled from `axle_runtime/axle/*.axle` by `build.rs`.
- `RUNTIME_METADATA` — bincode-serialised class definitions (merged with `STDLIB_METADATA` in `axle_cli::pipeline` behind a `OnceLock`).

Every `unsafe` block across `arena`, `refcount`, `memory`, `fs_shims`, `exception`, `mutex`, `ffi`, `thread`, `marshal` and `simd_dispatch` carries an explicit `// SAFETY:` comment documenting the invariants relied on (alignment, header presence, single-writer, …).

## Linkage shape (R-08)

`axle_runtime` ships as `crate-type = ["staticlib", "rlib"]`.

- The `staticlib` half (`libaxle_runtime.a`) is linked into every user binary by `axle_codegen::binary` via `lld`.
- The `rlib` half is depended on by `axle_sema`, `axle_codegen`, `axle_cli` and `axle_stdlib` for shared type definitions (`AxleException`, `marshal::*`, class-name constants consumed by `axle_hir::stdlib_metadata`).

What R-08 forbids is _string-literaling runtime symbol names on the compiler side_: every such name flows through `axle_common::abi::*`.

## See also

- [`../memory/`](../memory/) — the model the runtime implements
- [`../stdlib/`](../stdlib/) — the rest of the standard library
