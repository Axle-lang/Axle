# Memory allocation stamps

**What.** Three sema stamps decide how memory is allocated: which tier an
allocation lands in (`alloc_routing`), whether a hand-written grow is folded
into one `realloc` (`realloc_idiom`), and whether a fresh object needs its
memory zeroed before its constructor runs (`zero_init`).

**Why.** Codegen must not choose a tier, a fill strategy or a grow shape from
the shape of the HIR: two derivations of one fact diverge silently, and the
binary frees a block with the wrong deallocator (CONV-001). The three stamps
below are the only place those facts are written.

**How.** Each stamp is written once by a sema pass and read by one codegen
function:

```text
escape_analyse ───▶ HirNewArray.confinement                       ─▶ (read by alloc_routing and drop_insertion, not codegen)

alloc_routing ─┬─▶ HirAllocation.strategy / HirNewArray.strategy ─▶ mem::new_array, mem::frame_buffer, alloc::tier_resolver
               └─▶ ArrayRepeat.strategy + fill_byte + headered       ─▶ aggregates/array/{repeat,fill}.rs

realloc_idiom ─┬─▶ HirNewArray.supersedes                          ─▶ mem::new_array (grow via the runtime)
               └─▶ HirProgram.has_buffer_realloc                      ─▶ read::program::array_header_is_write_once

zero_init     ───▶ HirProgram.requires_zero_init                     ─▶ read/class/policy.rs::needs_zero_init
```

## The stamps at a glance

| Field | Type | Writer pass | Reader (codegen) | Meaning |
|---|---|---|---|---|
| `HirAllocation.strategy`, `HirArenaAllocation.strategy` | `HirAllocStrategy` | `alloc_routing` | `alloc::tier_resolver` | the tier of a single-object allocation |
| `HirNewArray.confinement` | `FrameConfinement` | `escape_analyse` (`hir_passes::escape::frame_confinement`), through `HirNewArray::set_confinement` | none — `alloc_routing` and `drop_insertion` read it through `HirNewArray::lives_in_frame` | the buffer is reachable only from its own frame, so it may live in a frame slot and owes no release |
| `HirNewArray.strategy` | `HirAllocStrategy` | `alloc_routing` | `mem::new_array`, `mem::frame_buffer` | the tier of `new T[n]` |
| `HirNewArray.runtime_check` | `ArrayCountCheck` | `alloc_routing`, downgraded by `array_count_check_downgrade` | `mem::new_array` | emit the `count >= 0` guard or not |
| `HirNewArray.data_init` | `DataInit` | `Zeroed` from the builder; `unzeroed_alloc`, through `HirNewArray::set_data_init`, relaxes it to `Unzeroed` | `mem::new_array`, `mem::frame_buffer` | what the payload holds on return; codegen clears it only when `Zeroed` and the tier does not zero it itself |
| `HirNewArray.supersedes` | `Option<Box<HirReallocSource>>` | `realloc_idiom` | `mem::new_array` | this allocation replaces an older buffer; the copy and the free are gone |
| `HirProgram.has_buffer_realloc` | `bool` | `realloc_idiom` | `read::program::array_header_is_write_once` | some header is rewritten in place, so no length load may be `!invariant.load` |
| `ArrayRepeat.strategy`, `ArrayRepeat.fill_byte` | `HirAllocStrategy`, `Option<u8>` | `alloc_routing` | `aggregates/array/{repeat,fill}.rs` | the tier, and the byte the memset uses (`None` selects the element loop) |
| `ArrayRepeat.headered` | `bool` | `hir_builder` (the slot decides) | `aggregates/array/repeat.rs` | the buffer carries the `[capacity \| length]` header |
| `HirProgram.requires_zero_init` | `HashMap<TypeId, bool>` | `zero_init` | `read/class/policy.rs::needs_zero_init` | a fresh instance needs `memset(self, 0)` before its constructor |

The sema-side modules are `hir_analyses::memory::alloc_routing`,
`hir_analyses::memory::array_count_check_downgrade`, `hir_passes::idioms::realloc_idiom`
and `hir_analyses::memory::zero_init`. `alloc_routing` also reads one input the
escape row writes, `HirNewArray.confinement`, from
`hir_passes::memory::escape::frame_confinement`.

## `alloc_routing`

Decides the allocation tier for every allocation-shaped HIR node and stamps it.
Its one input is the shape of the allocation: a constant size and count, the
element type, and whether the buffer is headered.

**Object allocations get a fixed default.** For a single object the escape
decision is already encoded in the variant (`StackAlloc` versus `HeapAlloc`), so
the pass sets only a default strategy:

| Variant | Strategy written |
|---|---|
| `HeapAlloc`, `StackAlloc` | `LibcMalloc` (the strategy field is not the stack decision; the variant is) |
| `SharedAlloc` | `SharedAlloc` |
| `ArenaAlloc` | `ArenaBump` |

**Array allocations** are decided from the shape. The thresholds
(`STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`) live in `axle_common::limits`;
the classifier and the runtime huge-page allocator read the same constants.

- `NewArray` takes `SharedAlloc` when its holder is a `Shared<T>` handle (the
  handle owns the header); `StackAlloca` when `lives_in_frame` holds — stamped
  `Confined` and a constant count of plain scalars whose header-plus-data region
  fits `STACK_ALLOC_BYTES_MAX`, with no runtime guard; otherwise, above the huge
  threshold, `HugeCalloc` while `data_init` is `Zeroed` (the kernel's pages are the
  zeros) and `HugeAlloc` once it is `Unzeroed`, and `LibcMalloc` below it or
  on a non-constant size.
  `decide_new_array` is the single classifier: the allocation site and the
  scope-exit release (`allocates_in_frame`, read by `drop_insertion`) both call
  it, so a buffer the frame holds is never freed.
- `ArrayRepeat` takes `StackAlloca` for a byte-replicable fill within the stack
  threshold, `LibcCalloc` or `HugeCalloc` for a zero fill above it, and
  `LibcMalloc` or `HugeAlloc` otherwise. An `uninit_ok` buffer skips the fill and
  is routed by size alone. A `headered` buffer is always `LibcMalloc`.

**`fill_byte`** is the one byte-replicability decision for an `ArrayRepeat`:

- `Some(b)` when the constant fill is one byte repeated across the element
  width (a zero, `-1` as `0xFF`, `+0.0`);
- `None` otherwise. `-0.0` is excluded, because its sign bit breaks uniformity.

Codegen reads the byte to pick the `memset` path or the element loop. The stack
tier and the memset share one precondition (`fill_byte.is_some() &&
total <= STACK_ALLOC_BYTES_MAX`), so the two decisions cannot disagree.

**`headered`** records whether the buffer flows into a dynamic `T[]` slot. It is
not a second decision: the node's type already says it. `Array { Dynamic }` when
headered, `HeapOwned<T>` when not. A buffer allocated with a header but typed
without one is freed sixteen bytes past its start. See
[`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md)
for the header routing.

**Ordering.** `alloc_routing` runs after the `unzeroed_alloc` transform, so it sees
the final `ArrayRepeat.uninit_ok` and `HirNewArray.data_init`: the huge flavour
is picked from the second. The schedule
([`../../../../../crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`](../../../../../crates/2-sema/axle_sema/src/hir_analyses/schedule.rs))
states the dependency.

**Inline `T[N]` places need no tier.** A `T[N]` field is not a buffer slot: its
declaration is its layout. Constructing such a place is lowered to the place's
own N elements (an `ArrayInit`) and never reaches `alloc_routing`, so it has no
tier, no fill byte and no free. The slot is read from
`coerce::into_slot::SlotKind` (`Place` for a field, a struct slot or a call
argument; `Binding` for a local annotation, which may still demote to a heap
buffer). A fill that would have to be repeated N times and reads or calls is
refused with **E0773**.

## `realloc_idiom`

Folds a hand-written `realloc` (allocate a bigger buffer, copy the live prefix,
release the old one) into one stamped allocation. It **deletes the copy and the
free** that it subsumes.

```text
before:  p2 = new T[n2]; copy(p1 -> p2, live); drop p1   # three statements
after:   p2 = new T[n2] [supersedes = old p1]          # one allocation
         codegen: realloc(p1, n2) as one grow call        # copy and free are gone
```

The stamp:

| Stamps onto | Field | Meaning |
|---|---|---|
| `HirNewArray` | `supersedes: Option<Box<HirReallocSource>>` | the buffer replaced (`old`), the element count the deleted copy preserved (`preserved`), and whether that copy was proven in bounds or guarded (`copy_bounds: CopyBounds`) |
| `HirProgram` | `has_buffer_realloc: bool` | the program holds at least one such stamp |

**What is recognised.** The fact is *a buffer copied into another and then
released*. Growth, shrink-to-fit and compaction are all instances; the
recogniser does not key on a grow helper. The copy is one of three spellings:

| Spelling | Count it preserves | Guard it keeps |
|---|---|---|
| a bulk `ArrayCopy` from `0` | the range's end | none (only a proven bulk copy is subsumed) |
| `while (i < n) { dst[i] = src[i]; i = i + 1 }` | `n` | `Checked` when either access is guarded |
| `for (i of 0..n) { dst[i] = src[i]; }` | `n` | `Checked` when either access is guarded or the loop carries a bounds precheck |

The range loop must be exclusive and start at the literal `0`, and its body must
be the one store; anything else preserves no leading prefix or deletes work with
the loop.

The place holding the buffer can be
re-pointed in two ways, and each brings its own proof:

| | The allocation overwrites the place | The allocation is bound to a temp, then published |
|---|---|---|
| Shape | `let old = self.data; self.data = new T[n]; copy; drop old` | `let bigger = new T[n]; copy; drop self.data; self.data = bigger` |
| Old block's only name after the allocation | the local `old` | `self.data`, until the store |
| Proof required | no other mention of that local in the block (a local is unreachable from a callee) | the allocation, copy, free and store form a straight-line span with no call and no other mention of the old buffer |
| Why the name-based proof fails here | not applicable | a place hanging off `self` is reachable from any callee |

**A guarded copy keeps its guard.** A copy loop whose accesses are `Checked`
aborts at the first index past either buffer; `realloc` aborts on nothing. Such
a copy is stamped `CopyBounds::Checked`, and codegen (`mem::realloc_guard`)
compares the count to the old length (0 for a null buffer) and the new count
before the `realloc`. The count is evaluated at the allocation, so the fold
requires it to read the same value there as at the copy. A bulk `ArrayCopy` is
folded only when `BulkBounds::Proven`.

**The program flag is the withdrawal half.** A stamped allocation grows the block
through `realloc`, which rewrites the live `[ capacity | length ]` header in
place. So no length load in the program may carry `!invariant.load`. The flag is
raised when a stamp *lands*, not when the pass runs: `false` is the permissive
answer, so it belongs to the pass that creates the hazard. Codegen gates the
length metadata on it in `mem::index::length`.

**Which bodies may be rewritten.** The rewrite is destructive and one-shot, and
`supersedes` is `#[serde(skip)]`. A body that is lowered here and also re-lowered
elsewhere (a generic stdlib class's method, or a trait's default method) would
ship a copy and a free that are gone with no stamp to travel with them. So in a
stdlib build only a body that stays in this compilation is rewritten; a user
compile rewrites every body. `may_rewrite` in `hir_passes::idioms::realloc_idiom`
holds this gate. The carry rule itself lives in `axle_stdlib::build_modules::metadata`.

**`StringBuilder._reserve` stays an explicit copy in the shipped stdlib.**
`branch_outline` runs before `realloc_idiom` and moves the growth into
`reserve$tail`, a free function, which the stdlib-build gate refuses. That
refusal is also what keeps `has_buffer_realloc` honest: the flag is a property
of one `HirProgram`, a user compile cannot see a fold made inside the stdlib's
bitcode, and a user program reads the builder's `data.length` under
`!invariant.load`. The same code written in a user program folds (guard:
`realloc_growth_published.axle`); the absence in the stdlib is pinned by
`crates/6-tools/axle_cli/tests/integration/string_builder_grow_ir.rs`. Folding it
would need the flag per buffer, or carried with the stdlib metadata.

**Runtime path.** Codegen grows the block through `__axle_runtime_buffer_realloc`
on the header base. That call is `realloc` for a libc block, and
allocate-copy-release for a mapping of the huge tier, since `realloc` on a mapping
aborts. Ignoring the stamp emits an allocation nothing fills, so `supersedes` is
the one stamp on this page that a consumer may not skip.

**Ordering.** The pass requires `alloc_routing` and `template_body`. On an
un-instantiated generic template every gate is answered by `TypeParam`, and
`ArrayElementCleanup::classify` answers `None` for that type, so the free reads as
block-only. The gates would then be decided for a body codegen never emits, so the
pass must not run before the template is instantiated. The free it subsumes is
inserted by `drop_insertion`, which the fold must see first.

**Guards.** `realloc_growth.axle` (bind-the-old) and
`realloc_growth_published.axle` (publish-the-new) under
`tests/samples/compile_pass/optimize/` are run by the integration corpus, and
the `realloc_idiom_ir` tests pin the emitted shape. Each sample reads its exit
code out of the grown buffer, so a fold that drops the copy without honouring
the stamp is a wrong exit code, not a green IR count.

## `zero_init`

Stamps `HirProgram.requires_zero_init`, one entry per indexed type: `true` when
a fresh allocation needs a `memset(self, 0)` before its constructor, `false` when
the constructor provably writes every field (`ctor_inits_all`).

The fact is per **type**, not per allocation site. The same map serves the
`*Alloc` nodes and the bare `Foo(args)` constructor-call path.

| Reader | Behaviour |
|---|---|
| `read/class/policy.rs::needs_zero_init` | absent key reads as `true` (conservative) |

The domain is wider than the classes that carry `ClassFacts`. A struct and an
exception are allocated through the same pipeline and zeroed by the same rule,
so the fact has no per-class home. A reader that looked the class facts up
instead would find no entry for them and re-add a memset this analysis proved
dead.

The pass runs after `ctor_init`, since it reads `ctor_inits_all`. The dependency
is declared to the scheduler.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`bounds-and-length.md`](bounds-and-length.md): length-driven bounds and array dimensions
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md): the allocation tier lowering matrix
- [`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md): header routing and the inline `T[N]` places

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `HirAllocStrategy::StdlibFfiHandle` | a declared variant with no producer in `alloc_routing`; codegen refuses it with an internal error at `alloc/tier_resolver.rs` (`resolve_tier`), `mem/new_array.rs` (both tier dispatches) and `aggregates/array/repeat.rs` | a stamp in `hir_analyses::memory::alloc_routing` if a handle class ever reaches the allocator |
