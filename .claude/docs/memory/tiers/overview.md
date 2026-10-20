# The four tiers — overview

**What.** A storage tier is the place an object lives: the stack frame, the
function's arena, the owned heap, or a refcounted shared block. Every allocation
belongs to exactly one tier.

**Why.** The tiers trade cost against lifetime. A frame slot is free to create and
to drop, but it lives only as long as the call. A shared block costs an atomic
count and lives as long as any owner. The compiler picks the cheapest tier that
still covers the object's real lifetime.

**How.** The rest of this page gives the four tiers in one table, then the
decision path that picks one, then the alignment rule every tier meets.

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local by escape analysis | LLVM `alloca` | Frame pop | none |
| **Arena** | Request-scoped, ≥1 lifetime crossing | inlined bump pointer (`axle_arena_alloc_slow(size, …)` on chunk exhaustion) | `axle_arena_reset_to_mark` (O(chunks-since-mark); the whole-pool `axle_arena_reset` is never codegen-emitted) | none |
| **Heap (owned)** | `new T(...)` that's neither stack nor arena | `malloc` (single objects; large `T[]` buffers use the huge tier — see [`huge-alloc.md`](huge-alloc.md)) | explicit `free` / dtor | none |
| **Shared** | Long-lived collections, cross-thread `spawn`, ctor return | `axle_shared_alloc(size)` | atomic refcount → `axle_shared_free(ptr)` | 16 B (strong + weak `AtomicU32` + payload `size`) |

The HIR carries one variant per tier:

```
HirExprKind::StackAlloc(HirAllocation)
HirExprKind::ArenaAlloc(HirArenaAllocation)
HirExprKind::HeapAlloc(HirAllocation)
HirExprKind::SharedAlloc(HirAllocation)
```

Codegen dispatches via [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) (`alloc/heap.rs::lower_alloc` over `AllocKind`).

## How the tier is picked

1. The user writes `let x = new Foo()` — sema emits `HirExprKind::HeapAlloc` by default.
2. The user writes `let x = new shared Foo()` (sugar) or `let x : Shared<Foo> = new shared Foo()` (annotated) — sema emits `HirExprKind::SharedAlloc` typed `HeapShared<Foo>`.
3. The [`escape::promote_stack_allocations`](../ownership/escape-analysis.md) pass rewrites `HeapAlloc`s that don't escape into `StackAlloc`.
4. The compiler emits `HirExprKind::ArenaAlloc` when context (request lifetime, frame) justifies.
5. *Not implemented:* long-lived containers auto-promoting their elements to `Shared<T>`. The user opts in with `Shared<T>` or `new shared T(...)`.

```
                       new T(...)  /  T[N]  /  malloc<T>(n)
                                │
                new shared T(...)?  ── yes ──▶ HirExprKind::SharedAlloc
                                │                (HeapShared<T>, step 2)
                                │ no (default: HirExprKind::HeapAlloc, step 1)
                                ▼
        escape::EscapeCollector — does the alloc reach an escape
        position (return/throw, retaining callee, field, enum
        payload, collection, spawn, …)?
                                │
                ┌───────────────┴───────────────┐
                │ no                             │ yes — stays HeapAlloc
                ▼                                 (step 3 declines)
        StackPromoter: HeapAlloc → StackAlloc
                                │
        arena/ sub-pass — frame-escape fixpoint: does the value
        escape only to scope-only positions, on a class whose
        non-trivial teardown (if any) has a registered dtor?
                                │
                ┌───────────────┴───────────────┐
                │ yes                            │ no — stays HeapAlloc
                ▼
        HeapAlloc → ArenaAlloc (step 4)
```

`malloc<T>(n)` (dynamic-size arrays) never enters this diagram — it is its own
node, tiered by `decide_malloc_array`: the heap by default, and a frame slot for
a constant-count buffer of plain scalars that only its own frame reaches (see
[`dynamic-arrays.md`](dynamic-arrays.md) §"The frame-resident buffer"). Full
detail on each arrow: [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md).

## Alignment

The `malloc`-family tiers hand back storage aligned to 16 bytes, and none to
more: `malloc`, the huge tier, and the payload after a `Shared` or
dynamic-array header. `limits::ALLOCATION_ALIGN` names that guarantee.
`SHARED_ALLOC_ALIGN` is asserted equal to it in
`crates/0-base/axle_common/src/limits.rs`. The arena bump is a separate case:
its chunks are 16-aligned (`ARENA_ALIGN`), and it rounds each object to its own
ABI alignment, so an arena address claims nothing beyond that.

A type may ask for more — a SIMD lane asks for its width, 32 bytes for an
`f64x4` — and is placed in that storage all the same. So emitted code never
claims more than 16 about an address: the kernel caps the alignment on every
load, store and memory intrinsic, and on every `align` attribute
(`claimable_align` in `crates/3-codegen/axle_codegen_kernel/src/attributes/align.rs`).
A claim of 32 would let LLVM pick an aligned move, which faults on that storage
from `-O2` on. A stack slot or a global that really is 32-aligned loses the
claim and nothing else: an aligned and an unaligned move cost the same on the
targets Axle emits for.

The ceiling is stated twice because it is two facts, in the two layers that own
them, and R-09 keeps Axle's out of the kernel: `MAX_CLAIMABLE_ALIGN` is the
back end's — the fundamental alignment of the 64-bit targets it emits for, which
is what any general-purpose allocator returns — and `limits::ALLOCATION_ALIGN`
is Axle's, what its own tiers are built to meet. `attrs/pointee.rs` is the one
layer that sees both, and asserts them equal at compile time; were the kernel's
the higher, an access through an arena or header-backed address would claim
alignment that tier never gave it.

Honouring the type's alignment instead would change every allocator and every
matching free — Windows frees an aligned block only through `_aligned_free` —
for no instruction the cap does not already get.

Guards: the `overaligned_lane_*` samples under `tests/samples/compile_pass/simd/`,
replayed at `-O2` by `opt_floor_equivalence`, and
`crates/6-tools/axle_cli/tests/integration/overaligned_storage_align_ir.rs`,
which reads the claim itself.

## Per-tier detail

- [`stack.md`](stack.md) — `alloca` + 32 KiB byte-replicable threshold
- [`heap.md`](heap.md) — `malloc` + ctor + dtor
- [`huge-alloc.md`](huge-alloc.md) — `__axle_runtime_huge_alloc` THP (Linux ≥ 2 MiB)
- [`arena.md`](arena.md) — bump + freelist + 64 KiB chunks + reset
- [`shared-refcount.md`](shared-refcount.md) — 16 B header (strong + weak `AtomicU32` + `u64` payload size)
- [`dynamic-arrays.md`](dynamic-arrays.md) — `malloc<T>(n)` / `free(arr)` element-type safety matrix + per-element cleanup walk

## See also

- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — `lower_alloc` / `AllocKind` dispatch on the codegen side
- [`../ownership/escape-analysis.md`](../ownership/escape-analysis.md) — how stack is selected
- [`../ownership/keywords.md`](../ownership/keywords.md) — `own`/`shared`/`mut`/`borrow` parametrise auto-promotion

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Automatic promotion of long-lived container elements to `Shared<T>` | Not implemented. The user opts in with `Shared<T>` or `new shared T(...)`. | A sema analysis over collection lifetimes, feeding `SharedAlloc`. |
| A type's own alignment above 16 bytes | Not honoured by any tier. Emitted code claims at most 16 about an address it did not place on the stack. | A change to every allocator and every matching free, not to the claim cap. |
| `malloc<T>(n)` in the arena | Not an arena candidate. A dynamic array is heap-tier, or a frame slot when its count is constant, its elements are plain scalars and only its own frame reaches it. | The promoter's kind filter in `hir_passes/memory/escape/`. |
| `malloc<T>(n)` frame slot for a buffer handed to a callee | Not placed in the frame: a buffer named beyond indexing stays heap, though a borrowing callee could not keep it. | A per-callee retention proof in `hir_passes/memory/escape/frame_confinement.rs`, as `collect_escaped_block` already does for `HeapAlloc`. |
