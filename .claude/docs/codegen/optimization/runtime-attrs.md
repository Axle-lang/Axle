# Runtime attrs — catalog for runtime fns

`hir_codegen/optimization/attrs/runtime_attrs.rs` — keyed table of pre-defined LLVM attributes for each runtime fn declaration.

**Three entry points:**

- `apply(ctx, symbol, fn_val)` — invoked at declaration time by `ProgramCodegen::declare_runtime_fn`; stamps the full catalog set.
- `apply_if_readonly_query(ctx, symbol, fn_val)` — stamps onto a native `@link_name` FFI declaration **only** when its row has `memory: Some(MemoryEffect::ReadOnly)`. Lifts read-purity without touching allocator/mutating rows (whose `allocsize`/`alloc_family`/return-`noalias` are only meaningful where codegen controls the ABI).
- `apply_if_native_producer(ctx, symbol, fn_val)` — the allocating-side counterpart; stamps return-`noalias` / `nofree` / `willreturn` on native `native_producer` rows (e.g. `__stringRepeat` / `__txtFormatDecimal`).

## Why a separate catalog

Runtime fns (`axle_arena_alloc_slow`, `__axle_runtime_huge_alloc`, `axle_shared_alloc`, `axle_throw`, `axle_mutex_lock`, …) have **fixed, known** semantics. No need to infer via sema analyses — we hardcode the attribute set per symbol.

## Shape

```rust
// optimization/attrs/runtime_attrs.rs
struct RuntimeAttrSet {
    nounwind: bool,
    noreturn: bool,
    returns_noalias: bool,          // `noalias` on the return slot
    nofree: bool,
    nosync: bool,
    willreturn: bool,
    cold: bool,                     // throw / panic / abort paths
    allocsize_args: Option<(u32, Option<u32>)>,
                                    // `Some((i, None))`     = `allocsize(i)` (malloc-shape)
                                    // `Some((i, Some(j)))`  = `allocsize(i, j)` (calloc-shape)
    allockind: Option<&'static str>,// "alloc,uninitialized" / "alloc,zeroed"
    alloc_family: Option<&'static str>,
                                    // "malloc" / "axle_shared" / "axle_huge" / "axle_arena"
    memory: Option<MemoryEffect>,   // typed memory(...) summary; None = LLVM default (full r/w)
    native_producer: bool,          // gates `apply_if_native_producer` (allocating-side rows)
}

const CATALOG: &[(&str, RuntimeAttrSet)] = &[ /* one row per symbol */ ];

pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
);
```

Symbol literals come from `axle_common::abi::symbol::*` — never hand-typed at the call site.

## What lands per symbol

| Symbol | nounwind | noreturn | returns_noalias | nofree | nosync | willreturn | cold | allocsize | allockind | alloc-family | memory |
|---|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|
| `axle_has_exception` / `axle_current_exception_class_id` | ✓ | — | — | ✓ | ✓ | ✓ | — | — | — | — | `read` |
| `axle_take_exception` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | — |
| `axle_string_byte_len` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `read` |
| `axle_string_byte_at` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `read` |
| `axle_string_char_count_prefix` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `read` |
| `axle_unhandled_exception` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | — |
| `__axle_throw` | ✓ | — | — | — | — | — | ✓ | — | — | — | — |
| `axle_native_throw` | ✓ | — | — | — | — | — | ✓ | — | — | — | — |
| `axle_panic_msg` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | — |
| `axle_panic_oob` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | — |
| `malloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `malloc` | — |
| `calloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(1, 0)` | `alloc,zeroed` | `malloc` | — |
| `free` | ✓ | — | — | — | — | ✓ | — | — | — | — | — |
| `__axle_runtime_huge_alloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `axle_huge` | — |
| `__axle_runtime_huge_calloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(1, 0)` | `alloc,zeroed` | `axle_huge` | — |
| `axle_shared_alloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `axle_shared` | — |
| `axle_arena_alloc_slow` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `axle_arena` | — |
| `axle_refcount_increment` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | — |
| `axle_refcount_decrement` | ✓ | — | — | — | — | ✓ | — | — | — | — | — |
| `axle_arena_allocate` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | — |
| `axle_arena_reset` | ✓ | — | — | — | — | ✓ | — | — | — | — | — |
| `axle_arena_mark` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: read` |
| `axle_arena_reset_to_mark` | ✓ | — | — | — | — | ✓ | — | — | — | — | — |
| `axle_mutex_lock` | ✓ | — | — | — | — | — | — | — | — | — | — |
| `axle_mutex_unlock` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | — |
| `__axle_now` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | — |
| `__axle_exit` | ✓ | ✓ | — | — | — | — | — | — | — | — | — |

**Conservative rows — rationale:**

- **`nofree` OFF** on `axle_refcount_decrement` (last drop → dtor + free), `axle_arena_reset` / `axle_arena_reset_to_mark` (recycle chunks) — LLVM keeps them on the alias/free graph. ON for non-freeing helpers like `axle_arena_mark`.
- **`nosync` OFF everywhere** — refcount inc/dec and mutex ops ARE synchronisation; they can't claim `nosync` even for caller-unobservable state.
- **`willreturn` OFF** on `axle_mutex_lock` (can block forever) and `__axle_exit` (never returns, also `noreturn`).
- **`axle_arena_allocate`** mirrors `axle_arena_alloc_slow` on nounwind/nofree/willreturn but omits allocsize/allockind/alloc_family (legacy slow path has no shape).
- **`axle_arena_mark` is `memory(inaccessiblemem: read)`** — receives no caller pointer, only reads thread-local allocator state. Cannot touch the `@axle_arena_cursor` global (internal, only inlined fast path names it). Plain `read` would permit caller-visible memory reads, forcing cursor reloads; inaccessiblemem bounds it correctly. The mutating helpers (`reset`, `reset_to_mark`, `alloc_slow`) write through passed pointers, so they cannot inherit this narrower summary.
- **`axle_coro_create` is `memory(argmem: readwrite, inaccessiblemem: readwrite)`** — reads the passed frame, writes the private task table, runs no user code (test-locked: `coro_create_bounds_memory_await_does_not`). **`axle_coro_await` carries no summary** — drives the event loop with access to any caller memory, so bounding it would let LLVM forward a stale load across a suspension (miscompile).
- **Native string producers** (`__stringRepeat` / `__txtFormatDecimal`) are bodyless native fns, so only `nounwind` is stamped upstream. Their catalog rows carry `native_producer: true`; `apply_if_native_producer` stamps noalias/nofree/willreturn for DSE of dead temporaries. Gate fires only on producer rows, never re-shaping allocators or mutating rows on foreign bindings.

The refcount **increment** runtime body uses a `Relaxed` atomic; the
catalog stamps only the LLVM function attributes, the ordering lives in
`axle_runtime` (see
[`../../memory/tiers/shared-refcount.md`](../../memory/tiers/shared-refcount.md)).
The invariants above are test-locked in `runtime_attrs::tests`.

Memory effects are emitted as the typed `memory(...)` attribute. The catalog's `memory` column is mapped by `attr::api::memory_effect_spec` and stamped via the kernel `apply_fn_memory_effect`, the same helpers the user-function path uses. `MemoryEffect::ReadOnly` packs to LLVM `memory(read)`; `MemoryEffect::InaccessibleMemRead` to `memory(inaccessiblemem: read)`. The legacy single-bit `readonly` fn-enum and the `argmemonly` / `inaccessiblememonly` enums are rejected by the LLVM verifier from version 16 onwards, so none of them is emitted.

## Benefit

- `returns_noalias` lets LLVM prove two freshly-allocated buffers don't alias — critical for vectorisation and inter-allocation CSE.
- `allocsize` lets LLVM know the returned buffer's size at the call site without re-deriving from the allocator body (CSE / DCE / hoist of allocator calls).
- `alloc-family` partitions the allocator graph so LLVM knows e.g. `axle_shared_alloc` returns can't be `free`d, `__axle_runtime_huge_alloc` returns can't be `axle_shared_free`'d.
- `cold` on throw / panic / abort paths lets the block-layout pass keep their bodies off the hot icache line and discourages inlining.

## Extensibility

To add a new runtime fn:

1. Add a row to `CATALOG` keyed by the `axle_common::abi::symbol::*` constant.
2. Attributes are automatically applied at declaration time by `ProgramCodegen::declare_runtime_fn`.
3. Lock the invariant with a regression test in `runtime_attrs::tests` (one test per family: allocator allocsize, alloc-family, exception-path cold, exception-poller readonly, arena-mark `inaccessiblemem: read` vs mutators, `free` is NOT `nofree`).

## See also

- [`overview.md`](overview.md)
- [`attrs-fn.md`](attrs-fn.md)
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
