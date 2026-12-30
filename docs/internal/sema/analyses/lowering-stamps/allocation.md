# Memory allocation stamps

**What.** The stamps that decide how memory is allocated and released: the tier
an allocation lands in (`alloc_routing`), the fold of a hand-written grow into one
`realloc` (`realloc_idiom`), the zero-fill before a constructor (`zero_init`), the
array count guards, and what a raising or retaining constructor owes.

**Why.** Codegen must not choose a tier, a fill strategy or a grow shape from
the shape of the HIR: two derivations of one fact diverge silently, and the
binary frees a block with the wrong deallocator (CONV-001).

**How.** Each stamp is written by a sema pass and read downstream, by codegen or by a later sema
pass. The main paths into codegen:

```text
escape_analyse ───▶ HirNewArray.confinement                       ─▶ (read by alloc_routing and drop_insertion, not codegen)

alloc_routing ─┬─▶ HirAllocation.strategy / HirNewArray.strategy ─▶ mem::new_array, mem::frame_buffer, alloc::tier_resolver
               └─▶ ArrayRepeat.strategy + fill_byte + headered       ─▶ aggregates/array/{repeat,fill}.rs

realloc_idiom ───▶ HirNewArray.supersedes                          ─▶ mem::new_array (grow via the runtime)

zero_init     ───▶ HirProgram.requires_zero_init                     ─▶ read/class/policy.rs::needs_zero_init
```

| Question | Section |
|---|---|
| Why heap, stack, arena or huge pages? | [`alloc_routing`](#alloc_routing) |
| Why no `realloc` in my grow loop? | [`realloc_idiom`](#realloc_idiom) |
| Why is the count still guarded? | [`array_count_check_downgrade`](#array_count_check_downgrade) |
| Why a `memset` before the constructor? | [`zero_init`](#zero_init) |
| Who frees a block when the constructor throws? | [`abandoned_release`](#abandoned_release) |
| Why is a fresh object never on the stack? | [`retention`](#retention) |
| Why does a call keep its argument alive? | [the result alias](#the-result-alias) |

## The stamps at a glance

| Field | Type | Writer pass | Reader (codegen) | Meaning |
|---|---|---|---|---|
| `HirAllocation.strategy`, `HirArenaAllocation.strategy` | `HirAllocStrategy` | `alloc_routing` | `alloc::tier_resolver` | the tier of a single-object allocation |
| `HirAllocation.ctor`, `HirArenaAllocation.ctor` | `CtorDisposition` | `ctor_inline` (`HirAllocation::set_ctor`); the arena promotion copies it from the heap node | `alloc::site::AllocSite` | the constructor body was spliced at the site, so codegen emits no constructor call |
| `HirNewArray.confinement` | `FrameConfinement` | `escape_analyse` (`hir_passes::escape::frame_confinement`), through `HirNewArray::set_confinement` | see [below](#hirnewarrayconfinement) | see [below](#hirnewarrayconfinement) |
| `HirNewArray.strategy` | `HirAllocStrategy` | `alloc_routing` | `mem::new_array`, `mem::frame_buffer` | the tier of `new T[n]` |
| `HirNewArray.count_proof`, `ArrayRepeat.count_proof` | `Box<ArrayCountProof>` (`check` + `ceiling`), one shape on both | see [below](#hirnewarraycount_proof) | see [below](#hirnewarraycount_proof) | see [below](#hirnewarraycount_proof) |
| `HirNewArray.data_init` | `DataInit` | see [below](#hirnewarraydata_init) | `mem::new_array`, `mem::frame_buffer` | what the payload holds on return; codegen clears it only when `Zeroed` and the tier does not zero it itself |
| `HirNewArray.supersedes` | `Option<Box<HirReallocSource>>` | `realloc_idiom` | `mem::new_array` | this allocation replaces an older buffer; the copy and the free are gone |
| `ArrayRepeat.strategy`, `ArrayRepeat.fill_byte` | `HirAllocStrategy`, `Option<u8>` | `alloc_routing` | `aggregates/array/{repeat,fill}.rs` | the tier, and the byte the memset uses (`None` selects the element loop) |
| `ArrayRepeat.data_init` | `DataInit` | see [below](#arrayrepeatdata_init) | `aggregates/array/repeat.rs`, handed to `mem::new_array` for the headered buffer | whether the allocation clears the block before the fill; a zeroed block with a zero fill needs no fill after it |
| `ArrayRepeat.headered` | `bool` | `hir_builder` (the slot decides) | `aggregates/array/repeat.rs` | the buffer carries the `[capacity \| length]` header |
| `HirProgram.requires_zero_init` | `HashMap<TypeId, bool>` | `zero_init` | `read/class/policy.rs::needs_zero_init` | a fresh instance needs `memset(self, 0)` before its constructor |
| `HirFunction.receiver_retention` | `Retention` | `retention` (pre-check) | escape through `OwnershipFacts::allocation_may_park_receiver` | `Kept`: the constructor leaves a copy of `self` behind, so its allocation is neither stack- nor arena-promoted |
| `HirFunction.result_alias` | `ResultAlias` | `result_alias` (pre-check, after `retention`), `memory/result_alias.rs` | see [below](#hirfunctionresult_alias) | see [below](#hirfunctionresult_alias) |
| `HirFunction.unwind_owner` | `Option<UnwindOwner<u32>>` | see [below](#hirfunctionunwind_owner) | see [below](#hirfunctionunwind_owner) | see [below](#hirfunctionunwind_owner) |
| the block release of an allocation's `UnwindEdge`, read as `UnwindReplay::abandoned` | `AbandonedBlockRelease` | `abandoned_release` (analyses), through `UnwindEdge::set_abandoned_block_release`; never serialised | `alloc/heap.rs::lower_alloc` (through `AbandonedBlock::owed`) and the `spawn new` thunk (`ConstructorLaunch::abandoned`) | what the raised constructor edge releases of the block: `HeapFree`, `SharedRelease`, or `Withheld` (the default, a leak) |

### Stamps that need more than a table cell

#### HirNewArray.confinement

- **Reader:** none — `alloc_routing`, `drop_insertion` and `arena_usage` read it through `HirNewArray::lives_in_frame` / `lives_in_arena`
- **Meaning:** the buffer is reachable only from its own frame and a placement reclaims it there — a frame slot, or an arena bump a rewind closes: the function's, or the per-iteration rewind of the loop whose body declares it — so it owes no release

#### HirNewArray.count_proof

- **Writer:** the sign guard of a `new T[n]` seeded by `alloc_routing` (`HirNewArray::set_count_check`, from the count's shape); both halves on both kinds concluded by `array_count_check_downgrade`, through `HirExprKind::set_array_count_proof`. Both doors conclude through `ArrayCountProof::concluded_by`, which only ever discharges the sign guard and only ever tightens the ceiling, so no write order puts a guard back. Never serialised: a carried body arrives with both guards and is re-stamped by the compile that consumes it, so a stdlib build stamps its own bodies as a user build does
- **Reader:** `mem::new_array` (from `payload_lowerers::new_array`, and from `aggregates/array/repeat.rs` for the headered `T[n](v)`), the ceiling as `CountBound`; the HIR side reads it through `HirExprKind::array_count_proof`
- **Meaning:** `check`: emit the `count >= 0` guard or not; `ceiling`: the proven upper bound of the count, which discharges the `count x sizeof` overflow trap when the product fits

#### HirNewArray.data_init

- **Writer:** `Zeroed` from the builder; `unzeroed_alloc`, through `HirNewArray::set_data_init`, relaxes it to `Unzeroed` once a single fill loop (`for` or counted `while`) or a two-level `for` nest provably writes every slot before any read, through values whose calls are all direct calls to functions that cannot raise or suspend; it refuses a null fill, an owning element, a buffer used or a count rewritten before the fill ([`structural.md`](../../transforms/structural.md#unzeroed_alloc--skip-zero-fill))

#### ArrayRepeat.data_init

- **Writer:** `alloc_routing`, through `HirExprKind::set_array_repeat_data_init`, beside `fill_byte`: `Zeroed` for a zero fill, `Unzeroed` for any other fill or an `unzeroed_alloc`-elided one; never serialised (a carried body arrives `Zeroed`)

#### HirFunction.result_alias

- **Reader:** `OwnershipFacts::arguments_named_by_result`: escape (`OriginMap`, `collector`, arena `frame_escape`), `drop_insertion` (`join_backing`, the flag candidates, `bindings::result_names`, `returns_fresh`), `own_arg_temps`
- **Meaning:** which argument the result names: `Input { index }` (the receiver handed back, a parameter returned whole), `NoInput`, `AnyInput` (a native the stdlib declares as returning a receiver field included); `Unread`, read as `AnyInput`, for a body no stamp reached

#### HirFunction.unwind_owner

- **Writer:** `drop_insertion` prologue (`hir_passes/memory/drop_insertion/program/unwind_owners.rs`), the kernel's `decide_unwind` over `receiver_retention` and the field plan
- **Reader:** `abandoned_release` (below), which folds it into the edge's release; the `drop_insertion` walk, which files the field releases
- **Meaning:** `Some(Allocation { fields })`: a block the constructor abandons by raising is freed on the unwind edge, after the constructor released each of `fields` it had written; `Some(Leaked { reason })` and `None` leave both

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
| `HeapAlloc`, `StackAlloc` | `LibcUnzeroed` (the strategy field is not the stack decision; the variant is) |
| `SharedAlloc` | `SharedAlloc` |
| `ArenaAlloc` | `ArenaBump` |

A `new unzeroed T[n]` whose element owns something is settled back to `Zeroed` here
(`HirNewArray::settle_unzeroed_request`): the teardown walks every slot, so a slot nobody wrote
must read null. A generic body learns its element type only once instantiated.

**The other array forms get a fixed tier.**

| Form | Strategy |
|---|---|
| a dynamic `T[]` literal (`HeapArrayInit`) | `LibcUnzeroed`, header-bearing, never stack or arena |
| a spread or concat (`ArrayConcat`) | `decide_array_concat`: a run-time size, so no constant huge tier |

**Array allocations** are decided from the shape. The thresholds
(`STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`) live in `axle_common::limits`;
the classifier and the runtime huge-page allocator read the same constants.

`NewArray` takes, in order:

| Tier | When |
|---|---|
| `SharedAlloc` | its holder is a `Shared<T>` handle (the handle owns the header) |
| `StackAlloca` | `lives_in_frame`: stamped `Confined`, a constant count of plain scalars whose header-plus-data fits `STACK_ALLOC_BYTES_MAX`, no runtime guard |
| `ArenaBump` | `lives_in_arena`: `Confined`, plain scalars, any other count, never grown |
| `HugeZeroed` / `HugeUnzeroed` | above the huge threshold, according to `data_init` (`Zeroed`: the kernel's pages are the zeros) |
| `LibcUnzeroed` / `LibcZeroed` | below the threshold, or a non-constant size |

- **Confinement of the arena shape.** The escape pass confines it outside every
  loop, or in the body of a loop whose turn keeps its arena storage to itself.
  `loop_arena_scope` later stamps that question as the loop's rewind; it is asked
  first through the same engine (`loop_arena_scope::IterationArena`), counting every
  allocation that may still reach the arena
  ([`arena.md`](../../../memory/tiers/arena.md#scratch-buffers--new-tn-in-the-arena)).
- `decide_new_array` is the single classifier. The allocation site and the
  scope-exit release (`reclaimed_with_frame`, read by `drop_insertion`) both call
  it, so a buffer the frame or a rewind reclaims is never freed.

`ArrayRepeat` takes `StackAlloca` for a byte-replicable fill within the stack
threshold, `LibcZeroed` or `HugeZeroed` for a zero fill above it, and
`LibcUnzeroed` or `HugeUnzeroed` otherwise. An elided-fill buffer skips the fill and
is routed by size alone. A `headered` buffer, and one whose count or element size is not a
constant, is always `LibcUnzeroed`.

**`fill_byte`** is the one byte-replicability decision for an `ArrayRepeat`:

- `Some(b)` when the constant fill is one byte repeated across the element
  width (a zero, `-1` as `0xFF`, `+0.0`);
- `None` otherwise. `-0.0` is excluded, because its sign bit breaks uniformity.

Codegen reads the byte to pick the `memset` path or the element loop, and the
`data_init` stamped beside it (`Zeroed` exactly when the byte is `Some(0)` and the
fill is not elided) to decide whether a headered block is cleared. The stack
tier and the memset share one precondition (`fill_byte.is_some() &&
total <= STACK_ALLOC_BYTES_MAX`), so the two decisions cannot disagree.

**`headered`** records whether the buffer flows into a dynamic `T[]` slot. It is
not a second decision: the node's type already says it. `Array { Dynamic }` when
headered, `HeapOwned<T>` when not. A buffer allocated with a header but typed
without one is freed sixteen bytes past its start. See
[`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md)
for the header routing.

**Ordering.** `alloc_routing` runs after the `unzeroed_alloc` transform, so it sees
the final `ArrayRepeat.fill_elision` and `HirNewArray.data_init`: the huge flavour
is picked from the second. The schedule
([`crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs`](/crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs))
states the dependency.

**Inline `T[N]` places need no tier.** A `T[N]` field is not a buffer slot: its
declaration is its layout.

Constructing such a place is lowered to the place's own N elements (an
`ArrayInit`). It never reaches `alloc_routing`, so it has no tier, no fill byte and
no free.

The slot is read from `coerce::into_slot::SlotKind`:

| `SlotKind` | Slot |
|---|---|
| `Place` | a field, a struct slot or a call argument |
| `Binding` | a local annotation, which may still demote to a heap buffer |

A fill that would have to be repeated N times and reads or calls is refused with
**E0773**.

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

**What is recognised.** The fact is *a buffer copied into another and then
released*. Growth, shrink-to-fit and compaction are all instances; the
recogniser does not key on a grow helper. The copy is one of three spellings:

| Spelling | Count it preserves | Guard it keeps |
|---|---|---|
| a bulk `ArrayCopy` from `0` | the range's end | none (only a proven bulk copy is subsumed) |
| `while (i < n) { dst[i] = src[i]; i = i + 1 }`, entered with `i` at `0` | `n` | `Checked` when either access is guarded |
| `for (i of 0..n) { dst[i] = src[i]; }` | `n` | `Checked` when either access is guarded or the loop carries a bounds precheck |

The range loop must be exclusive and start at the literal `0`, and its body must
be the one store; anything else preserves no leading prefix or deletes work with
the loop.

**Every spelling starts at slot zero.** The count is a number of *leading*
elements, so a copy that starts above zero is not the prefix a grow preserves:

| | A copy from `lo` | The grow that would replace it |
|---|---|---|
| Elements kept | `hi - lo` | `hi` |
| Slots `[0..lo)` | as the allocator returned them | the old buffer's contents |

Each spelling states its start in its own way:

| Spelling | Where the start is written | What is required |
|---|---|---|
| bulk `ArrayCopy` | in the statement | the range's lower bound is the literal `0` |
| `for (i of 0..n)` | in the statement | the same |
| `while (i < n)` | in a counter the loop does not initialise | the counter holds `0` on entry |

For the `while` loop, `CopiedPrefix::starts_at_slot_zero` reads the statements
of the block ahead of the loop:

1. It takes the last one that names the counter.
2. That statement must set the counter to the literal `0`, as a declaration or
   as a store.

A counter declared outside the block, or read or written between that statement
and the loop, proves nothing. The loop then stays a loop: a missed fold, never a
wrong value.

Guard:
`tests/samples/compile_pass/memory/regrow_copy_starting_above_zero_keeps_the_new_slots_zero.axle`.

The place holding the buffer can be
re-pointed in two ways, and each brings its own proof:

| | The allocation overwrites the place | The allocation is bound to a temp, then published |
|---|---|---|
| Shape | `let old = self.data; self.data = new T[n]; copy; drop old` | `let bigger = new T[n]; copy; drop self.data; self.data = bigger` |
| Old block's only name after the allocation | the local `old` | `self.data`, until the store |
| Proof required | no other mention of that local in the block (a local is unreachable from a callee) | the allocation, copy, free and store form a straight-line span with no call and no other mention of the old buffer |
| Why the name-based proof fails here | not applicable | a place hanging off `self` is reachable from any callee |

The published spelling reaches the recogniser in either order of its release. A
field store releases what it displaces after the store, from a snapshot, so the
compiler writes `copy; let snap = self.data; self.data = bigger; free(snap)`. The
copy, snapshot, store and free are then adjacent, the snapshot is named nowhere
else, and the stamp names `self.data` itself, since the snapshot is declared
after the allocation it would have to reach. The fold deletes the snapshot with the copy
and the free: the stamp takes over its initialiser, and a surviving `let` would repeat
that node id.

**A guarded copy keeps its guard.** A copy loop whose accesses are `Checked`
aborts at the first index past either buffer. `realloc` aborts on nothing.

Such a copy is stamped `CopyBounds::Checked`. Codegen (`mem::realloc_guard`)
then compares the count to the old length (0 for a null buffer) and the new count
before the `realloc`.

- The count is evaluated at the allocation, so the fold requires it to read the
  same value there as at the copy.
- A bulk `ArrayCopy` is folded only when `BulkBounds::Proven`.

**Which bodies may be rewritten.** The rewrite is destructive and one-shot, and
`supersedes` is `#[serde(skip)]`.

A body that is lowered here and also re-lowered elsewhere (a generic stdlib
class's method, or a trait's default method) would ship a copy and a free that are
gone, with no stamp to travel with them.

So in a stdlib build only a body that stays in this compilation is rewritten. A
user compile rewrites every body. `may_rewrite` in `hir_passes::idioms::realloc_idiom`
holds this gate. The carry rule itself lives in `axle_stdlib::build_modules::metadata`.

**`StringBuilder._reserve` stays an explicit copy in the shipped stdlib.**
`branch_outline` runs before `realloc_idiom` and moves the growth into
`reserve$tail`, a free function, which the stdlib-build gate refuses. The same
code written in a user program folds (guard: `realloc_growth_published.axle`);
the absence in the stdlib is pinned by
`crates/6-tools/axle_cli/tests/integration/string_builder_grow_ir.rs`.

**Runtime path.** Codegen grows the block through `__axle_runtime_buffer_realloc`
on the header base. That call is `realloc` for a libc block, and
allocate-copy-release for a mapping of the huge tier, since `realloc` on a mapping
aborts. Ignoring the stamp emits an allocation nothing fills, so `supersedes` is
the one stamp on this page that a consumer may not skip.

**Ordering.** The pass requires `alloc_routing` and `template_body`.

On an un-instantiated generic template every gate is answered by `TypeParam`, and
`ArrayElementCleanup::classify` answers `None` for that type, so the free reads as
block-only. The gates would then be decided for a body codegen never emits. So the
pass must not run before the template is instantiated.

The free it subsumes is inserted by `drop_insertion`, which the fold must see first.

**Guards.** `realloc_growth.axle` (bind-the-old) and
`realloc_growth_published.axle` (publish-the-new) under
`tests/samples/compile_pass/optimize/` are run by the integration corpus, and
the `realloc_idiom_ir` tests pin the emitted shape. Each sample reads its exit
code out of the grown buffer, so a fold that drops the copy without honouring
the stamp is a wrong exit code, not a green IR count.

**What it files.** A block that allocates an array and releases one is a
candidate (`crates/2-sema/axle_sema_passes/src/hir_passes/idioms/realloc_idiom/site.rs`), and files one
[decision-journal](../decision-journal.md) line under its first allocation,
subject `ReallocFusion`. A lone `free_array` is no candidate. The recognisers
answer with the plan or the premise they stopped at, so the refusal is the one
the rewrite took; when both spellings fail, the furthest premise is the one
filed.

| outcome | when |
|---|---|
| applied, `GrowCopyFoldedIntoRealloc` | the stamp landed; the detail says whether the copy was proven or one comparison stands in front of the `realloc` |
| declined, `NoRecognisedGrowShape` | neither order of the grow anchors in the block |
| declined, `ReleaseCarriesElementCleanup` | no grow anchors and a release tears down each element |
| declined, `AllocationTierCannotRealloc` | the allocation is another tier, zero-filled over owning elements, or already stamped |
| declined, `CopyNotALeadingPrefix` | no statement copies the old buffer into the new one as a `0..n` prefix |
| declined, `CopyCounterNotProvenZero` | a `while` copy's counter is not set to `0` by the last statement naming it |
| declined, `ReplacementAllocationNotAdjacent` | the replacement's allocation is not reached from the copy through inert bindings |
| declined, `CheckedCountMovesBeforeTheAllocation` | a guarded copy's count cannot be read at the allocation |
| declined, `OldBufferStillNamed` | another statement, or the tail, names the old buffer or its snapshot |

The stdlib-build gate (`may_rewrite`) skips whole bodies before any block is
looked at and files nothing: a native, machine, template or unreached body, and a
stdlib body that travels, are no candidates here.

## `array_count_check_downgrade`

Concludes, for every counted allocation (`new T[n]`, headered `T[n](v)`), the two
guards of its count from the interval `range` recorded for the count node: the
`count < 0` sign guard, dropped when the interval proves `>= 0`, and the ceiling
that discharges the size-overflow trap, stamped when the interval has a
non-negative floor and an upper end that fits `u64`. Both are written into the
allocation's `ArrayCountProof`; codegen reads that, never the interval table.

It files two [decision-journal](../decision-journal.md) lines per allocation of
an emitted body, subject `ArrayCountGuard`, one per guard, derived from the same
verdicts as the stamp. A template body is stamped and not journalled.

| guard | applied | declined |
|---|---|---|
| sign | `ProvenNonNegativeCount` | `CountRangeNotProven` (no interval, or the empty one), `CountMayBeNegative` |
| ceiling | `CountBoundedAbove` | `CountRangeNotProven`, `CountMayBeNegative` (a negative floor makes the upper end say nothing about the unsigned size), `CountNotBoundedAbove` |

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

## `abandoned_release`

Stamps, on the unwind edge of every allocation whose constructor this site calls,
what the edge releases of the block when the constructor raises
(`AbandonedBlockRelease`). The block exists before the constructor runs and no local
names it, so no cleanup can reach it: the allocation owes it back, or nobody does.

| Tier (the node's variant) | Constructor's `unwind_owner` | Stamped |
|---|---|---|
| `HeapAlloc` | `Allocation { .. }` | `HeapFree` |
| `SharedAlloc` | `Allocation { .. }` | `SharedRelease` |
| `StackAlloc`, `ArenaAlloc` | any | `Withheld`: the frame or the arena reclaims it |
| any | `Leaked { .. }`, `None` | `Withheld` |
| a site whose constructor was spliced in (`CtorDisposition::InlinedAtSite`) | any | `Withheld`: no call, no raised edge |

The tier half is `Tier::abandoned_block_release`. Whether the edge exists at all is
the constructor's `may_throw`, the poll every call reads. The plain `new` lowering and
the `spawn new` thunk read this one stamp, so the two doors cannot disagree on whether
a block is freed.

**When.** An analyses row: `unwind_owner` is concluded inside `drop_insertion`, and
every transform that clones or rebuilds an allocation node runs before the analyses.
Overwritten on every site, so a clone carries no stale verdict.

## `retention`

Stamps `HirFunction::receiver_retention` on every constructor it can read: what the
constructor does with the object it builds. A constructor that raises abandons the
block its allocation obtained, and the allocation frees it on the unwind edge only for
a `Contained` one; a constructor that parked `self` in a field, a collection or a
callee that may keep it would otherwise leave a reference to freed memory. The verdict
`HirFunction::unwind_owner` is decided from this retention and the field plan, so
`drop_insertion` stamps it (`hir_passes/memory/drop_insertion/program/unwind_owners.rs`), not this pass.

The walk is the capture walk `nocapture` already reads
(`axle_sema_facts::ownership::param::capture`), relaxed at two positions:

| Position | Cleared when |
|---|---|
| `super(…)` | the base constructor the node names is itself contained |
| a call argument, `self` or `&self.f` | the call only lends it (`OwnershipFacts::lends_address`): no party holds it once the call returns, and the call's value cannot carry an object address (`HirProgram::object_address_in`) |

The second is what keeps `self.fill(i)` in a constructor from counting as a copy. Read
as one, it kept every object whose constructor calls one of its own methods off the
stack and the arena, and the escape analysis then left that object with no holder to
release it.

The address of a place inside the receiver is lent the same way: `self.spot.root()`
on a struct field hands the method `&self.spot`, a pointer into the object, exactly
as `self.fill(i)` hands it `self`. This walk clears that address when it is lent to a
call; `nocapture` still counts it as taken (`CapturePolicy::lent_place_address`:
`LentPlaceAddress::CountsAsTaken` there, `IsRead` for this walk). The
`drop_insertion` hand-off set reads every interior address as its place, wherever it
goes (`CapturePolicy::interior_address`, in
[`abi.md`](abi.md#param_ref_attrs)).

The value half asks about the object's address, not about storage its fields own,
which is why it is not `lends_arg`'s question:

| Call's value | Verdict |
|---|---|
| a number, `void`, a `string`, a struct, tuple or array of those | `Absent`: a `string` addresses a literal or a buffer of its own, never the inside of an object |
| a class, `Shared<T>`, a raw `ptr`, a closure, a future, a type parameter | `Possible`: the call keeps the receiver |

A wrong `Absent` frees, or parks in a frame slot, an object the callee's result
still points into; a wrong `Possible` is a leak. Every type the walk cannot see
through answers `Possible`.

`ReceiverWalk` (`axle_sema_facts::ownership::param::receiver`) is the walk;
the ownership kernel's `RetentionTable` solves the greatest fixpoint over the base
chain. The verdict is `Contained`, `Kept { at }` (where the first copy left, from
the walk's capture channel) or `Unread` (native, body-less, a machine: outside the
solve). The solve always converges, so the pass holds it as an invariant: an
unconverged answer, read as "every constructor keeps its receiver", would
heap-allocate every object and release none.

The raising-path owner is the ownership kernel's `decide_unwind` over that verdict:
`Allocation` for a contained receiver, `Leaked { ReceiverParked }` for a kept one,
`Leaked { ReceiverUnread }` for an unread one. Every constructor is asked as one that
may raise, since nothing this early proves otherwise; whether the raising path exists
is the poll codegen emits from `may_throw`, and codegen picks only the release that
matches the tier.

**When.** A pre-check row, before `factory_inline` and `ctor_inline` splice bodies into
constructors. Escape analysis and the allocation lowering read this one stamp rather
than two verdicts taken at two points of the pipeline. A transform after the stamp may
sharpen a body (kept before, contained after: a leak on a raising path) but must never
make a contained receiver leave; `axle_sema/tests/receiver_retention.rs` re-runs the
walk over every `compile_pass` sample's final program and holds that direction.

| Reader | Behaviour |
|---|---|
| `hir_analyses::abandoned_release` | only `unwind_owner == Some(Allocation { .. })` lets the tier's release onto the edge, whatever fields it names: a declared leak or an unstamped constructor leaves the block on the throwing path |
| `OwnershipFacts::allocation_may_park_receiver` (escape `collector::mark_retained_ctor_args`, arena `frame_escape`) | a `Kept` constructor escapes its own allocation: never `stack`, never arena, released by the holder; an `Unread` one is left where it was: it is a stdlib constructor compiled into `stdlib.bc`, and the stdlib build refuses one its own solve did not find `Contained` (`crates/5-stdlib/axle_stdlib/build_modules/constructor_retention.rs`, guarded by `crates/5-stdlib/axle_stdlib/tests/bodiless_constructor_retention.rs`). Read as parking, every stdlib object would be released by nobody |

### The result alias

The next pre-check row, `result_alias`, stamps `HirFunction::result_alias`: which
argument a function's result names, when it is one. It requires `retention`, whose
constructor verdicts the returns-fresh proof reads, and runs before the inliners for
the same reason that row does. A method returning `self` hands the caller its receiver back
under a second name, so a caller that moves the result moves the receiver, and a
result that escapes escapes the receiver.

| Verdict | When | What a caller reads |
|---|---|---|
| `NoInput` | the returns-fresh proof says the caller owns the result alone, or the result carries no storage; any other native, whose result the stdlib contract makes fresh | no argument |
| `Input { index }` | every return path is the receiver or one borrowed parameter, whole, or a call whose verdict maps to it; a bodiless stdlib function whose body the stdlib build solved as handing that argument back (`stdlib_returned_arguments`) | that argument: the binding is its second name |
| `AnyInput` | a body the solve read and could not narrow (a returned field, two parameters on two paths); a native the stdlib declares as returning a field of its receiver (`stdlib_opaque_returns`) | every argument holding a pointer |
| `Unread` | a body no stamp reached: a machine, a function synthesised after the stamp | every argument holding a pointer, as `AnyInput` |

The walk (`hir_passes::memory::result_alias`) states each body's return sources; the
ownership kernel's `ResultAliasTable` solves them over the call graph, from `AnyInput`
down, so every round is a sound answer. A `string` result is left to the
string-ownership passes, and a strong-refcounted one carries its own count.

A stdlib function reaches a program bodiless, so its verdict comes from the build that
compiled it, on `HirFunctionExport::returned_argument`:

| The stdlib function | What the export carries | What the consumer states to the solve |
|---|---|---|
| an Axle body the build solved as `Input` (`StringBuilder::append` and the `ProcessBuilder` setters are `return self`) | that position | `Input { index }` |
| a native, whose Rust body the build cannot read | nothing | the fresh reading above (`NoInput`, or `AnyInput` for `stdlib_opaque_returns`) |
| any other | nothing | the fresh reading above |

So a stdlib method that hands its receiver back is written as an Axle body, never as a
native returning the receiver: a handle class edits itself through a `void` native the
body calls, then `return self` (`ProcessBuilder::addArg` over `__addArg`).

`stdlib_class` files the position on `HirProgram::stdlib_returned_arguments`, which
`result_alias`, `ResultSources` and the owned-string producers read. Without it, a
binding of a fluent call is a second owner: `let c = b.addArg(x);` would release the
builder's handle twice, and `return sb.append(x)` would keep `sb` in the frame it
escapes.

A precise verdict is followed down a chain (`OwnershipFacts::arguments_named_by_result`):
`b.setEnv(k, v).setDirectory(d)` names `b`, so the binding joins `b` rather than the
unnamed inner call. A call in the chain that is anything less than one argument whole
stops it.

`OwnershipFacts::result_alias` answers per call target, so every reader gets the same
verdict for one call. A function value (`Indirect`) is `AnyInput`, since it may be any
function. A constructor, a builtin and an extern (`Import`) are `NoInput`: they
allocate, compute or return a raw address, and run no body that hands back a view.
Naming too many arguments costs a tier or a leak, and naming too few frees one value
twice, so every unknown answers on the leak side. Guarded by the door's tests
(`axle_sema_facts` `ownership/retention/aliases/tests.rs`), by
`test_result_alias_native_declared_borrowed_any_input` and
`test_result_alias_native_exported_returning_its_receiver_names_input_zero`, and end to
end by `tests/samples/compile_pass/stdlib/process_builder_chain_bound_to_a_name_closes_once.axle`
and `tests/samples/compile_pass/stdlib/text/string_builder_returned_through_append_outlives_its_frame.axle`.

| Reader | Behaviour |
|---|---|
| escape (`OriginMap`, `collector::mark_reaching_allocs`, `reassign_sources`, arena `frame_escape`) | a binding of the result holds the named arguments' allocations: when it escapes, they escape |
| `drop_insertion` `join_backing` and the flag candidates | a result naming one argument joins that argument's backing at the declaration, exactly as `let b = a;` does: moving `b` withholds `a`, and a flag serves a move on one path. A `Shared<T>` argument is never joined: it is released through its count, and the release of the result would run on the handle |
| `drop_insertion` `bindings::result_names` | a result naming several arguments, or stored by an assignment, withholds every named argument when the name moves: a leak, never a second release |
| `returns_fresh` | a callee handing back the argument it was given returns what that argument is in the caller: a fresh local through `me()` stays `SoleOwner` |
| `own_arg_temps` (`OwnershipFacts::result_names_an_argument`) | a call result that may name one of its arguments is a view with an owner already, so no temporary is named for it: a leak at worst, never a second release |

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`bounds-and-length.md`](bounds-and-length.md): length-driven bounds and array dimensions
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md): the allocation tier lowering matrix
- [`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md): header routing and the inline `T[N]` places

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `HirAllocStrategy::StdlibFfiHandle` | a declared variant with no producer in `alloc_routing`; codegen refuses it with an internal error at `alloc/tier_resolver.rs` (`resolve_tier`), `mem/new_array.rs` (both tier dispatches) and `aggregates/array/repeat.rs` | a stamp in `hir_analyses::memory::alloc_routing` if a handle class ever reaches the allocator |
