# Memory allocation stamps

Three stamps coordinate allocation-tier decisions and the fill-value shortcut.

## `alloc_routing`

Decides the allocation tier for every alloc-shaped HIR node and
stamps the variant.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirAllocation` | `strategy: HirAllocStrategy` | `StackAlloca` / `LibcCalloc` / `HugeCalloc` / `LibcMalloc` / `HugeAlloc` / `ArenaBump` / `SharedAlloc` / `StdlibFfiHandle` |
| `HirArenaAllocation` | `strategy` | same enum |
| `HirMallocArray` | `strategy`, `runtime_check: MallocRuntimeCheck` | `None` / `RequireNonNegative`; downgraded to `None` by `malloc_check_downgrade` once `range` proves the count `>= 0` |
| `HirExprKind::ArrayRepeat` payload | `strategy`, `fill_byte: Option<u8>` | strategy enum; `fill_byte` = the repeating byte or `None` |

Thresholds (`STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`) live in
`axle_common::limits`. The classifier reads them and the runtime
huge-page allocator reads the same constants — no drift opportunity.

For an `ArrayRepeat`, the same pass stamps `fill_byte`: the single
byte-replicability decision (`byte_replicable_fill_byte`) — `Some(b)` when the
constant fill value is one byte replicated across the element width (a zero, a
`-1` → `0xFF`, `+0.0`; `-0.0` is excluded, its sign bit breaks uniformity),
else `None`. Codegen reads the byte to pick the `memset` fast path vs the
open-coded element loop instead of re-classifying the lowered value (CONV-001);
a `uninit_ok` buffer skips the fill entirely and keeps `fill_byte = None`. The
stack-alloca tier and this byte share the precondition (`fill_byte.is_some() &&
total <= STACK_ALLOC_BYTES_MAX`), so the two decisions cannot disagree. The
sibling `headered: bool` on the same node records whether the buffer flows into
a dynamic `T[]` slot (`malloc<T>`-style `[capacity | length]` header) or stays a
headerless local. It is not a second decision: the node's own type says the same
thing — `Array { Dynamic }` when headered, `HeapOwned<T>` when not — because the
header and the type are what one slot asked for, and a buffer allocated with a
header that is typed without one is freed sixteen bytes past its start.

`collections::array_repeat_impl` reads one more thing about the destination —
whether there is one that already owns storage. A `T[N]` **field** is not a
buffer slot at all: its declaration *is* its layout, so the enclosing object
holds the N elements and a pointer has nowhere to land. Reaching such a place,
the constructor is lowered to the place's own N elements (an `ArrayInit`, the
shape `[v, v, …]` already builds) and never reaches `alloc_routing` at all — no
tier, no fill byte, no free, because nothing is allocated. The place is read
from `coerce::into_slot::SlotKind`: a field, a struct slot or a call argument's
parameter is a `Place`; a local binding's annotation is a `Binding`, which fixes
the value's type and leaves storage to the compiler, so a `let a : u8[128]` can
still demote to a heap buffer. A fill the compiler would have to
repeat is refused with **E0773** rather than evaluated N times.

Must run **after** the `uninit_alloc` transform so the classifier
sees the final `ArrayRepeat.uninit_ok`.

## `realloc_idiom`

Folds a hand-written `realloc` — allocate a bigger buffer, copy the live
prefix across, release the old one — into a single stamped allocation, and
**deletes the copy and the free** it subsumes.

| Stamps onto | Field | Meaning |
|---|---|---|
| `HirMallocArray` | `supersedes: Option<Box<HirReallocSource>>` | the buffer replaced (`old`), the element count the deleted copy preserved (`preserved`), and whether that copy was proven in bounds or guarded (`copy_bounds: CopyBounds`) |
| `HirProgram` | `has_buffer_realloc: bool` | this program holds at least one of those stamps |

Both payload expressions (`old`, `preserved`) belong to the enclosing body, so
every `HirVisit` walk descends into them as it does any other child — skipping
them would leave an id-remap or a reference validation blind to a live subtree.

The program-level flag is the withdrawal half. A stamped allocation grows the
block through `realloc`, which rewrites the live `[ capacity | length ]` header
in place, so no length load anywhere may carry `!invariant.load` — codegen reads
the flag through `read::program::array_header_is_write_once`. It is raised when a
stamp *lands*, never when the pass runs: `false` is the permissive answer, so it
belongs to the pass that creates the hazard
([`../../../codegen/lowering/memory/addressing.md`](../../../codegen/lowering/memory/addressing.md)).

Codegen reads the field in `mem::malloc_array` and grows the block through
`__axle_runtime_buffer_realloc` on the header base — a `realloc` for a libc
block, an allocate-copy-release for one of the huge tier's mappings; ignoring it
emits an allocation nothing
fills, so this is the one stamp on this page a consumer may not skip. The
fact recognised is *a buffer copied into another and then released* — growth,
shrink-to-fit and compaction are instances; it is not keyed on a grow helper.

The place holding the buffer can be re-pointed on either side of the copy, and
each spelling brings its own proof:

- **the allocation overwrites the place** (`let old = self.data; self.data =
  malloc(n); copy; free(old)`) — the old buffer then survives only in `old`, so
  scanning the block for every other mention of that local is a complete proof
  that nothing reads it afterwards (a local is not reachable from a callee).
  The block **tail** counts as a mention;
- **the allocation is bound to a temp and published afterwards** (`let bigger =
  malloc(n); copy; free(self.data); self.data = bigger`) — the place keeps
  naming the old block until the store, and a place hanging off `self` *is*
  reachable from any callee, so the name-based proof does not hold. The span
  from the allocation to the store is required to be straight-line and inert
  instead: copy, free and store adjacent, and only bindings whose initialiser
  is a pure arithmetic leaf naming nothing of the old buffer between the
  allocation and the copy. No call can observe the stale place, and no path can
  leave the block with it unpublished. The free here is typically the one
  `drop_insertion` splices in ahead of the store, which is the same fact spelled
  by the compiler rather than by hand.

| | overwrites the place | bound to a temp, published after |
|---|---|---|
| Shape | `let old = self.data; self.data = malloc(n); copy; free(old)` | `let bigger = malloc(n); copy; free(self.data); self.data = bigger` |
| Old block's only name after the allocation | the local `old` | `self.data` itself, until the store |
| Proof required | scan the block for every other mention of that local (a local is unreachable from a callee) | the allocation → copy → free → store span is straight-line and inert: no call, no other mention of the old buffer, between the allocation and the copy |
| Why the name-based proof fails here | — | a place hanging off `self` is reachable from any callee, so absence-of-mention on the local alone proves nothing |

**A guarded copy keeps its guard.** A copy loop whose accesses are `Checked`
aborts at the first index past either buffer, and `realloc` aborts on nothing,
so such a copy is stamped `CopyBounds::Checked` and codegen
(`mem::realloc_guard`) compares the count, before the `realloc`, to the old
length (0 for a null buffer) and the new count — aborting at
`min(old, new)` as the loop did. The count is evaluated at the allocation, so
the fold requires it to read there what it reads at the copy: a literal, or a
pure read of a place that no statement between the allocation and the copy can
write (a binding, or a call-free store into another place). A bulk
`ArrayCopy` is folded only when `BulkBounds::Proven`.

The remaining gates are shared and each defaults to leaving the statements
alone: the copy runs source-to-destination at the same offsets, the free
releases the block only (`ArrayElementCleanup::None`), and the tier is
`LibcMalloc` with `zero_data == false` — no other tier's deallocator pairs with
`realloc`, and `realloc` cannot honour a zeroing contract on the tail it adds.

Three orderings pin the slot. After `drop_insertion` (which inserts the free it
subsumes) and `alloc_routing` (which stamps the tier it
gates on); and after `template_body`, which is a **correctness** dependency: on
an un-instantiated generic template every gate is answered by `TypeParam` —
`ArrayElementCleanup::classify` has no arm for it, so the free reads block-only
and the allocation not-zero-filled for *every* element type at once, including
the ones whose substituted clone is refused — on a body codegen never emits.

**Which compilation may rewrite a body.** The rewrite is destructive and
one-shot, and `supersedes` is `#[serde(skip)]`, so a body that is lowered here
*and re-lowered elsewhere* must be left whole: folding it would ship a copy and
a free that are gone with a stamp that did not travel — an allocation nothing
fills, and a shape no later run can recognise again. Exactly one class of body
is re-lowered elsewhere, the one `stdlib_metadata` carries: a generic stdlib
class's method (as `generic_body`, monomorphised per user compile) and a trait's
default method. So the gate is per-function, not per-build, and it proves the
*staying*: in a stdlib build only a **concrete class's method** is rewritten —
lowered once and reaching user programs as bitcode no later pass reads — while a
free function, a generic class's method, a generic function and a trait method
are refused together. A body wrongly thought to stay is the miscompile above; a
body wrongly thought to travel costs one copy. The carry rule itself lives in
`axle_stdlib::build_modules::metadata`; widening it means widening this gate.
In a user compile nothing travels onward and every body is rewritable.

`realloc_growth.axle` (bind-the-old), `realloc_growth_published.axle`
(publish-the-new) and the `realloc_idiom_ir` integration tests are the guard —
each sample reads its exit code out of the *grown* buffer, so a fold that drops
the copy without honouring the stamp, or one that leaves the free standing over
a block `realloc` already consumed, is a wrong exit code rather than a green IR
count.

## `zero_init`

Stamps the program-level `HirProgram::requires_zero_init:
HashMap<TypeId, bool>` — for every indexed type, whether a fresh
allocation needs a pre-ctor `memset(self, 0)` (`true` when no
registered ctor or `!ctor_inits_all`). The fact is per-*type* (it
depends only on the allocated type's ctor, not the allocation site),
so one map keyed by `TypeId` serves both the `*Alloc` HIR nodes and the
bare-`Foo(args)` constructor-call path. Codegen's
`read/class/policy.rs::needs_zero_init` reads the map (absent key →
`true`, conservative) instead of re-combining its `constructors` index
with `ctor_inits_all`; `alloc/heap.rs` reaches it through that one
reader. Must run **after** `ctor_init` (it reads `ctor_inits_all`).

The domain is wider than the definitions carrying `ClassFacts`: a struct
and an exception are allocated through the same pipeline and are zeroed
by the same rule, so the fact has no per-class home. A reader that
looked the class facts up instead would find no entry for them and
re-add a memset this analysis proved dead.

## See also

- `../lowering-stamps.md` — the master index
- `bounds-and-length.md` — length-driven bounds and array dimensions
- `../../memory/runtime/allocator-routing.md` — allocation tier lowering matrix
