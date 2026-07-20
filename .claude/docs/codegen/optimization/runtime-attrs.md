# Runtime attrs — catalog for runtime fns

`hir_codegen/optimization/attrs/runtime_attrs.rs` — keyed table of pre-defined LLVM attributes for each runtime fn declaration. The table is internal; callers reach it through three entry points: `apply(ctx, symbol, fn_val)` (invoked by `ProgramCodegen::declare_runtime_fn` at declaration time, stamps the full catalog set), `apply_if_readonly_query(ctx, symbol, fn_val)` (stamps the catalog set onto a native `@link_name` FFI declaration **only** when its row is `memory: Some(MemoryEffect::ReadOnly)` — a pure reader like `axle_string_byte_len` carries none of the allocation-shaping columns, so this lifts the read-purity summary onto the binding without touching the allocator/mutating rows whose `allocsize`/`alloc_family`/return-`noalias` are meaningful only where codegen controls the exact ABI), and `apply_if_native_producer(ctx, symbol, fn_val)` (the allocating-side counterpart, stamping the producer columns return-`noalias` / `nofree` / `willreturn` on a native `native_producer` row like `__stringRepeat` / `__txtFormatDecimal`).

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

These eight rows are conservative on purpose:

- **`nofree` is OFF** on the helpers that free or sit on the free chain —
  `axle_refcount_decrement` (last strong drop → dtor + `axle_shared_free`),
  `axle_arena_reset` (recycles chunks), and `axle_arena_reset_to_mark`
  (releases every chunk / big allocation taken since the mark) — so LLVM
  keeps them on the alias/free graph. It stays ON for the non-freeing
  helpers (`axle_arena_mark` snapshots counts and frees nothing).
- **`nosync` is OFF everywhere here.** Refcount inc/dec and the mutex ops
  *are* synchronisation, so they can't claim `nosync` even though they
  observe nothing the caller can name.
- **`willreturn` is OFF** on `axle_mutex_lock` (it can block forever) and
  on `__axle_exit` (it never returns — and so is `noreturn`).
- **`axle_arena_allocate`** mirrors `axle_arena_alloc_slow`'s nounwind /
  nofree / willreturn but omits the `allocsize` / `allockind` /
  `alloc_family` hints (the legacy slow path doesn't carry the shape).
- **`axle_arena_mark` is `memory(inaccessiblemem: read)`**, the one row
  whose summary is narrower than `read` on the *location* axis. The
  signature is `axle_arena_mark(cursor: i64) -> u64`: it receives no
  pointer, so it can reach no caller memory, and the chunk / big-alloc
  counts it reads are allocator-private thread-local state. It notably
  cannot touch `@axle_arena_cursor` — that global is `internal` and only
  the inlined fast path names it, which is why the mark site loads it and
  passes the *value* across the FFI boundary
  ([`../../memory/tiers/arena.md`](../../memory/tiers/arena.md)). Plain
  `read` would be too weak: it still permits reading caller-visible
  memory, forcing a reload of the cursor after every mark. The
  rewinding / bump-allocating helpers (`axle_arena_reset_to_mark`,
  `axle_arena_reset`, `axle_arena_alloc_slow`) write that state through
  the pointers codegen hands them, so none may inherit this summary.

- **`axle_coro_create` is `memory(argmem: readwrite, inaccessiblemem: readwrite)`**
  (`MemoryEffect::ArgAndInaccessibleMem`). It reads the frame passed to it,
  writes the private task table, and runs no user code — so it reaches no
  `other` memory (no caller global / heap it was not handed), and a load of
  a caller global stays live across the create. **`axle_coro_await` carries
  no memory summary at all**: it drives the event loop, resuming coroutines
  that can read and write any caller-visible global or heap object, so
  bounding it would let LLVM forward a stale load across a suspension a
  resumed coroutine mutated — a miscompile. The distinction is test-locked
  (`coro_create_bounds_memory_await_does_not`).
- **Native string producers earn their producer attributes through a second
  gate.** `__stringConcat` is codegen-emitted (declared via
  `declare_runtime_fn`, so `apply` stamps its full row), but `s.repeat(n)`
  and the decimal formatter behind `i64ToString`
  (`__stringRepeat` / `__txtFormatDecimal`) are bodyless *native* stdlib
  fns: their purity is not analysed, so only `nounwind` is stamped upstream.
  Their catalog rows carry `native_producer: true`, and
  `apply_if_native_producer` — the allocating-side counterpart of
  `apply_if_readonly_query` — stamps their `noalias` / `nofree` /
  `willreturn` on the native declaration, so a dead `.repeat` / decimal temp
  can be DSE'd. The gate fires only for producer rows, so no allocator or
  driving row is ever re-shaped on a foreign binding.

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

Adding a new runtime fn → add a row to `CATALOG` keyed by the `axle_common::abi::symbol::*` constant. The attribute set is automatically applied at declaration time by `ProgramCodegen::declare_runtime_fn`. Regression tests in `runtime_attrs::tests` lock the partition (one test per family of invariant : allocator allocsize, allocator alloc-family, exception-path cold, exception-poller readonly, arena-mark `inaccessiblemem: read` vs the arena mutators, `free` is NOT `nofree`).

## See also

- [`overview.md`](overview.md)
- [`attrs-fn.md`](attrs-fn.md)
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
