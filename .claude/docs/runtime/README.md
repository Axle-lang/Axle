# runtime — the pre-loaded `.axle` modules and `libaxle_runtime.a`

Two things share this name: the `.axle` modules loaded before any `std/*`, and
the Rust crate that becomes `libaxle_runtime.a`.

## The `.axle` side

Loaded **before** any `std/*`, so the exception cascade in `std/lang.axle` can
extend `Exception` from here. Both are auto-imported via `prelude.toml` — user
code needs no `use`.

| Page | Covers |
|---|---|
| [`console.md`](console.md) | `class Console` — typed stdio |
| [`lang.md`](lang.md) | the root types `Object` / `Exception` / `Closeable`, and the `@checked` roots |

Source: `crates/4-runtime/axle_runtime/axle/`. Native shims:
`crates/4-runtime/axle_runtime/native/`.

## The Rust side

`axle_runtime` produces `libaxle_runtime.a`, statically linked into every user
binary by `axle_codegen::binary`. Sources live under
`crates/4-runtime/axle_runtime/src/`, organised by taxonomy into `mem/`,
`concurrency/`, `ffi/`, `exception/` and `simd_dispatch/` — each mapped to a flat
module name by a `#[path]` attribute in `lib.rs` — plus top-level `lib.rs` and
`diag.rs`.

| Page | Modules |
|---|---|
| [`modules/memory.md`](modules/memory.md) | `arena`, `refcount` + `shared_obj`, `memory` (huge tier), `block_cache`, `shared_cache`, `string_cache`, `frame_pool`, `alloc_stats` |
| [`modules/concurrency.md`](modules/concurrency.md) | `thread`, `task_table`, `coro/` + `coro_scheduler` + `coro_round` + `io_poller`, `mutex` |
| [`modules/ffi-and-exceptions.md`](modules/ffi-and-exceptions.md) | `ffi` + `marshal/`, `fs_shims`, `exception/`, `axle_native_lang`, `diag` |
| [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) | which hot leaves are folded into user code, and why the fold stops where it does |

`simd_dispatch/` is documented with the rest of the SIMD subsystem rather than
here: [`../simd/cpu-dispatch.md`](../simd/cpu-dispatch.md).

### Three embedded blobs

| Blob | Contents |
|---|---|
| `RUNTIME_BITCODE` | `include_bytes!` of the bitcode `build.rs` compiles from `axle_runtime/axle/*.axle` |
| `RUNTIME_METADATA` | bincode-serialised class definitions, merged with `STDLIB_METADATA` in `axle_cli::pipeline` behind a `OnceLock` |
| `RUNTIME_NATIVE_IR` | the foldable leaves — see [`modules/native-ir-leaves.md`](modules/native-ir-leaves.md) |

## Linkage shape (R-08)

`axle_runtime` ships as `crate-type = ["staticlib", "rlib"]`.

```
                      ┌─ staticlib (libaxle_runtime.a) ─▶ linked into every user
axle_runtime ─────────┤                                   binary by axle_codegen::binary (lld)
                      └─ rlib ─▶ axle_sema, axle_codegen, axle_cli, axle_stdlib
                                 (shared type definitions only)
```

The `rlib` half exists for shared definitions — `AxleException`, `marshal::*`,
the class-name constants `axle_hir::stdlib_metadata` consumes.

What R-08 forbids is *string-literaling runtime symbol names on the compiler
side*: every such name flows through `axle_common::abi::*`.

## Limits

- **The staticlib is an opaque boundary.** A call from generated code into it is
  a real `call`, never inlined, except for the handful of leaves the native-IR
  fold reaches. There is no LTO plugin at the `lld` link step.
- **An allocation made *inside* the staticlib is invisible to `--alloc-stats`.**
  The redirect renames module-level declarations, and Rust code inside the
  archive makes no such call — the arena's chunks and `Shared<T>`'s blocks stay
  uncounted.
- **The huge tier is Linux-only.** Every other platform falls back to libc.

Every `unsafe` block across `arena`, `refcount`, `memory`, `fs_shims`,
`exception`, `mutex`, `ffi`, `thread`, `marshal` and `simd_dispatch` carries an
explicit `// SAFETY:` comment naming the invariant relied on (alignment, header
presence, single-writer, …).

## See also

- [`../memory/`](../memory/) — the model this runtime provides
- [`../memory/runtime/block-cache.md`](../memory/runtime/block-cache.md) — the recycler behind two of its allocators
- [`../concurrency/`](../concurrency/) — the two-worlds model `concurrency/` implements
- [`../stdlib/`](../stdlib/) — the rest of the standard library
