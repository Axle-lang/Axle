# Escape analysis and promotion

`new T(...)` always looks like a heap allocation in the source.
The compiler decides where it actually lives — and most of the
time, that's not the heap.

## Two-pass system

A pass in sema's HIR builder examines every `HeapAlloc` /
`ArenaAlloc` / `MallocArray` site and asks two questions :

1. **Does the value leave its declaring function ?** If no →
   rewrite to `alloca` (stack allocation). The frame pop reclaims
   the storage ; no `malloc` ever runs.
2. **Does it leave the request scope ?** If no but it leaves the
   declaring fn → route to the per-function **arena**. The
   `axle_arena_reset` at function exit releases every object
   allocated under the same scope in one chunk-recycling step.

Allocations that fail both checks (returned, thrown, stored into
a field of an escaping object, passed to a function that retains
them) stay on the heap — `libc::malloc` for owned bindings,
`axle_shared_alloc` for `Shared<T>`.

## What counts as "escape"

- Returned from the function.
- Stored into a field of a value that itself escapes.
- Thrown from the function.
- Assigned through an `Index` / `Deref` / `Field` lvalue whose
  receiver escapes.
- Passed to a callee whose parameter signature doesn't promise
  non-retention (callee captures into its own escape set).

The two-pass system is conservative — when in doubt, it stays on
the heap. False positives (would have been safe to stack-promote,
but went heap) are common at refactor boundaries ; false
negatives (escape that the analysis missed) would be unsound, so
the rules err strictly.

## Restrictions

Classes with a **user-declared destructor** stay off the arena.
The arena release is a bulk reset — running per-object dtors
during reset would defeat the performance model. Sema routes them
to heap or shared instead.

Stdlib **handle classes** (registry-backed integer handles like
`Mutex`, `BoundedChannel`, `ThreadPoolExecutor`) also bypass the
arena : the handle integer is registered with a separate
thread-local table that owns the actual Rust state.

## Routing strategy stamped on the HIR

Once sema has picked the tier, it stamps a variant on the HIR
node :

```
HirAllocStrategy {
    StackAlloca,       // alloca [N x T] in the entry block
    LibcCalloc,        // calloc — zero-initialised
    HugeCalloc,        // mmap + MADV_HUGEPAGE + zero-fill
    LibcMalloc,        // libc malloc
    HugeAlloc,         // mmap + MADV_HUGEPAGE, no zero-fill
    ArenaBump,         // inline bump pointer
    SharedAlloc,       // axle_shared_alloc (16-byte refcount header)
    StdlibFfiHandle,   // __axle_stdlib_<Class>_new(args) → i32 handle
}
```

Codegen reads the variant and emits the matching call — it never
re-inspects the allocation shape, never re-evaluates the size
threshold. Decisions live in sema ; codegen is a transcriber.

## Bookend behaviour you can rely on

- Every `let x = new T(...)` whose receiver provably doesn't
  escape becomes a stack alloca. Tight loops allocate at zero
  runtime cost.
- Every arena-eligible allocation is freed deterministically at
  function return. Peak arena RSS for a loop body whose
  allocations don't escape the iteration stays bounded by **one
  iteration's footprint** — the compiler emits
  `axle_arena_mark()` / `axle_arena_reset_to_mark()` around the
  body when it proves non-escape.
- Heap allocations above ~2 MiB route through the runtime's
  huge-page allocator (`mmap` + `MADV_HUGEPAGE`) instead of plain
  `malloc`. The threshold is one constant in
  `axle_common::limits`, shared by sema's decision and the
  runtime's allocator.

## See also

- [Memory model](../language/memory.md) — the user-facing tier
  rules and `defer`.
- [Loop and idiom rewrites](./loop-and-idiom-rewrites.md) — the
  other rewrite passes that touch allocations.
