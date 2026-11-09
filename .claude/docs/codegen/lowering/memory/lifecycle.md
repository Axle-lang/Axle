# Memory lifecycle — free paths, transitions, and intrinsics

**What.** The release side of memory: freeing buffers and objects, element cleanup, ownership transitions between `own` and `Shared`, weak references, and the null discipline.

**Why.** Every allocation must be released exactly once, through the allocator that made it. A release through the wrong allocator, or twice, is a crash that can surface far from its cause.

**How.** Sema decides the tier and the release shape and stamps them. `hir_codegen/{alloc,mem}/` emits the matching free or cleanup sequence.

## Bulk memory operations — `loops/idiom.rs`

`HirStmtKind::ArrayFill` and `HirStmtKind::ArrayCopy` are synthesised by sema's
`hir_passes::array_idioms` from `for i of lo..hi { arr[i] = … }` patterns and
their normalised C-style `for (i = lo; i < hi; i++)` twins. Both carry sema-stamped
fields codegen reads:

| Statement | Stamped field | Codegen emission |
|---|---|---|
| `ArrayFill` | `fill_byte: FillByte` | `@llvm.memset` with constant or runtime byte |
| `ArrayCopy` | `lower_mode: ArrayBulkMode` | `@llvm.memcpy.inline` or `@llvm.memcpy` |

- `FillByte::Const(b)` — byte-replicable constant (`extract_fill_byte`)
- `FillByte::Runtime(expr)` — loop-invariant runtime byte over a single-byte element
- `ArrayBulkMode::Inline { bytes }` — routes through `@llvm.memcpy.inline`
- `ArrayBulkMode::RuntimeIntrinsic` — falls back to `@llvm.memcpy`

Sema decides by folding `(hi - lo) * sizeof(elem)` against
`axle_common::limits::MEMCPY_INLINE_MAX_BYTES`.

## Dynamic-array layout and length

```
[ i64 capacity | i64 length ] [ T x capacity ]
                              ^ ptr returned to user
```

Codegen GEPs with negative offset to access the header (`arr.length`).

## Filling a literal

A `[a, b, c]` literal reaching a `T[]` slot (`aggregates/array/heap_init.rs`)
allocates that header-bearing buffer and fills it one of two ways. The choice
is codegen's, not a stamp: there is no sema fact to carry, since the elements
either fold to a constant run or they do not.

- **Every element constant** — the run *is* one `[N x T]` value, so it lands
  in a read-only global and the buffer is filled by one `@llvm.memcpy` out of
  it. The global goes through `define_content_addressed` in
  `crates/3-codegen/axle_codegen_kernel/src/globals.rs`, which gives it
  `private`, `constant` and `unnamed_addr` together — the last being the one
  that lets the linker fold two runs of equal bytes.
- **Any element not constant** — the slot loop: one element GEP off the user
  pointer and one store per slot.

The fold is an optimisation and never a correctness gate, so a refusal falls
through to the slot loop: `const_array` declines an element kind it will not
fold (a pointer, an array or a vector), and a composite whose extent is not a
literal at the site declines too. What the fold buys is the *default* shape —
a literal spelled `[0, 0, 2, 0x7d]` in the source otherwise costs one address
computation and one store per element in every caller of the function that
builds it.

Runs are numbered (`.arr.const.<n>`) rather than named from their contents:
two unequal runs must not collide on one symbol, and equal ones are folded by
the linker anyway.

A `T[N]`-targeted literal folds the same way and further — `array/init.rs`
returns the constant array itself, so no buffer is materialised at all.
`crates/3-codegen/axle_codegen/tests/const_array_literal_fill.rs` pins both
shapes on the pre-pipeline module.

## Array free — `alloc/array_free.rs`

Every dynamic-array backing buffer is released through the single tier-correct
emitter `tier_resolver::emit_buffer_free(cg, base, free_size)` in
`alloc/tier_resolver.rs` — the free-side mirror of `resolve_tier`.

The element walk of a `FreeArray` with a cleanup has this shape, with the
buffer free after the loop:

```
for i in 0 .. length:                 ; length read from the header
    slot = load buf[i]
    if slot == null: continue         ; sparse capacity
    run element_cleanup(slot)         ; per ArrayElementCleanup, see below
emit_buffer_free(base, free_size)     ; once the walk completes
```

### Parameters

- `base: ptr` — the real allocation base (header already adjusted by the caller)
- `free_size: Option<u64>` — sema-stamped tier discriminator, so codegen never
  re-derives the tier from a recomputed size (CONV-001):
  - `Some(n)` — the mmap'd huge tier: `__axle_runtime_huge_free(base, n)`
  - `None` — the libc tier: `libc::free(base)`

### Three entry points to `emit_buffer_free`

| Statement | Element cleanup | Lowering |
|---|---|---|
| `HirStmtKind::Free(ptr)` | none | a dynamic `T[]` operand takes the same header-reading, tier-dispatching free `FreeArray` uses (the tier is not knowable at the release site); everything else is `emit_buffer_free(base, None)` |
| `HirStmtKind::DropArray { ptr, has_header, free_size }` | none | tier-correct scope-exit release; `has_header` indicates `- ARRAY_HEADER_SIZE` |
| `HirStmtKind::FreeArray { ptr, element_cleanup: Some(block) }` | yes | per-slot loop before tier-dispatching buffer free |

### FreeArray element cleanup

For refcounted or destructor-bearing element types, a per-slot loop:
1. load the slot
2. null-check (sparse capacity)
3. run `element_cleanup` (a `RefcountDec` for `Shared<U>` elements — carrying a
   `RefcountAtomicity` that selects the atomic-vs-plain strong-count decrement
   and the conditional last-drop `Acquire` fence, exactly like the single-object
   path; a `<class>::__dtor + libc::free` pair for a heap class, the `__dtor` call present only when the class owns a destructor)
4. then a tier-dispatching buffer free once the walk completes

The variant tag on `ArrayElementCleanup` selects the per-slot shape:

| Tag | Element | Per-slot emission |
|---|---|---|
| `None` | POD | collapses to a single `libc::free(ptr)` |
| `RefcountDec(class)` | `Shared<U>` | `axle_refcount_decrement(slot)`; on the `== 1` branch, U's dtor (when `class` is `Some`) then `axle_shared_free(slot)` |
| `DtorThenFree(class)` | heap class, with or without `drop()` | `<class>::__dtor(slot)` when the class has one, then `libc::free(slot)` |
| `FreeString` | owned `string` | `axle_string_free(slot)` — no dtor branch; safe on a literal (the runtime no-ops on the static tag) and on a zeroed null slot |
| `WeakDec` | non-owning `Weak<U>` | `axle_weak_decrement(slot)` — never a strong dtor/free, so the `U` a live strong owner holds is untouched |

The cleanup reads the `[capacity|length]` header, recomputes the exact allocation
byte size, and routes through `__axle_runtime_huge_free(base, n)` (munmap when
`n ≥ HUGE_PAGE_MIN_BYTES`, `libc::free` otherwise) — so a field/local `T[]`
holding either a libc or an mmap'd huge buffer is released through the correct
allocator.

That recomputation is `array_total_bytes` with `CountBound::HeaderRoundTrip`, so
it emits a bare `mul` / `add` and not the checked pair: a capacity is in a header
only because a completed allocation put it there, and that allocation computed
this same total with this same formula and trapped rather than wrap. Guarding the
way back would guard against a value the program cannot hold, at one
`umul.with.overflow`, one `uadd.with.overflow` and one panic block per emission
site — and a function with two returns emits three.

### Tier resolver safety

`resolve_tier` refuses the storage-only strategies (`StackAlloca` / `ArenaBump` /
`StdlibFfiHandle`) with a typed `internal_err` — they own no runtime buffer
symbol and must never reach a heap-buffer free site.

## Element byte size — single SSOT

`aggregates/array/layout.rs` answers one question — *how many bytes does one
element of this array occupy?* — and every byte extent is a view of that
answer: the alloc request, the memset/memcpy length, the constant-folded GEP
offset, the `align` attribute.

`elem_size_bytes(cg, elem)` reads sema's own `HirType::storage_size_bytes` —
the byte count `alloc_routing` sized the allocation tier with, so a folded
request can never disagree with the tier chosen for it (CONV-001).

Codegen holds **no** parallel size table: there is no classification of the LLVM
type. The pointer-shaped element types (`string`, `own<T>`, `Shared<T>`, a
class element) are the one case sema leaves unsized — it routes every one of
them to the plain libc tier, so no size-driven decision was taken there — and
their width is read off the module's own pinned data layout (`AbiLayout::abi_size`)
so the extent still folds to a literal instead of a symbolic `ptrtoint sizeof`
constexpr that survives below `-O1`.

### Alignment derivation

`elem_alignment` is the element's **ABI alignment**, read off its LLVM type
with `AbiLayout::abi_alignment` — not off its byte size. A scalar's alignment
happens to equal its size, but a composite's does not: three `i32` fields are
twelve bytes and four-aligned, and deriving from the size claimed `align 1` for
them. `UNNAMED_ELEMENT_ALIGN` (1, in `axle_common::limits`) answers only when the element's LLVM type
cannot be named at all.

The same operand reaches the allocation, the `memset` and every `memcpy` through
the buffer, so all three agree by construction rather than by two derivations
that could drift.

### Guards and coverage

`array/fill.rs` carries the guard that `array_elem_storage_type` maps each
primitive to the LLVM type of that width, so a size read off it describes the
buffer the allocator really reserves; `tests/samples/compile_pass/l1d_float_array_element_width.axle`
catches the same drift end to end (`f32` sized as `f64` half-zeroes the buffer).
The alignment operand's own guard is `crates/6-tools/axle_cli/tests/integration/array_element_align_ir.rs`,
which reads `align 4` off a `Triple[]` whose element is twelve bytes — the shape
a size-derived view answered with `align 1`.

An `[a, b, c]` literal (`array/init.rs`) likewise carries a `debug_assert_eq!`
that the stamped `[N x T]` length equals `elements.len()` — defence in depth for
the `[0, i]` GEP addressing.

## Slot reclaim — `mem/reclaim_slot.rs`

`HirStmtKind::ReclaimSlot { place, cleanup }` releases the displaced element of
one owned collection slot **before** a mutator overwrites it.

Sema's reclaim rewrite stamps the node ahead of a `self.<arr>[slot] = elem`
store; `place` is the `receiver[idx]` read of the slot being overwritten (it
carries the store's `idx_signedness` / bounds policy). Codegen loads the current
value, skips a null slot (the same null-skip the `FreeArray` walk applies over
sparse capacity), and dispatches on the sema-stamped `ArrayElementCleanup`
disposition — reusing the per-slot cleanup emitters verbatim:
- `emit_free_string_slot`
- `emit_refcount_dec_with_drop`
- `emit_dtor_then_free`
- `alloc::trait_drop::emit_trait_teardown` (a `dyn Trait` slot, dispatched on its tag)

This is exactly one iteration of the `array_free` element walk without the loop.
The current block continues at `reclaim.cont` (`LL_RECLAIM_*` labels), so the
following store lowers into a live block.

### The two premises the reclaim rests on

Releasing a slot **before** the store that refills it is safe only under two
facts neither decided nor checkable in `mem/reclaim_slot.rs`; both are sema's,
and both are silent when they break — the IR stays well-formed and the program
reads freed memory.

- **The store's source may not read the slot.** The paired
  `self.<arr>[slot] = <value>` cannot evaluate `<value>` out of the slot just
  released, because `hir_builder::stdlib_class::instantiate::element_reclaim`
  mints a `ReclaimSlot` only for a store whose source is a bare `Param(_)` — a
  value already on the stack, naming no memory. The source-spelled
  `releaseSlot(arr, i)` path (`hir_builder::stmt::release_slot`) pairs the
  reclaim with a store of the empty value, which reads nothing either.
- **An unwritten capacity cell must read null.** The null-skip keeps a walk
  over sparse capacity from tearing down whatever the allocator left there, so
  the backing buffer must have been zeroed — decided elsewhere: a `new T[n]`
  is `DataInit::Zeroed` by default, and the one pass that relaxes the stamp,
  `unzeroed_alloc`, refuses any element that is not a plain scalar. Every element
  type reaching a non-`None` disposition here is therefore one the buffer was
  zeroed for. The two tables are separate and both exhaustive on `HirType`, so a
  new element type is answered in each or compiles in neither.

## Transitions — ownership shifts

### `own ↔ Shared<T>` boundary — `alloc/transitions.rs`

`HirExprKind::ShareOwned(inner)` and `HirExprKind::TryUnwrapShared(inner)` lower
the ownership transition:

#### `emit_share_owned` — own to Shared

1. `axle_shared_alloc(sizeof T)` — allocate the shared block
2. post-allocation `axle_has_exception()` poll — the runtime turns OOM into a
   catchable exception returning null
3. memcpy of the whole struct (the `__type_id` RTTI slot — leading for a normal
   class, trailing for a throwable one — is copied, so no separate `stamp_type_id`)
4. `libc::free(src)` — release the original owned pointer

The source operand is `Consumed` at sema and excluded from drop-insertion, so
the `free` here is the sole release. The copy size is `sizeof(T_static)`; sema
guarantees the operand's static type equals its dynamic type at a `wrap` site,
so no derived payload is truncated.

#### `emit_try_unwrap` — Shared to own

The speculative strong-count decrement IS the drop of this handle's reference →
branch on `== 1`:

- **Contended branch** (count > 1): **no** restore-increment — the reference is
  genuinely released (surviving holders free at their own scope exit, so it's
  leak-free) → `Nullable::None`
- **Unique branch** (count == 1): `libc::malloc` + memcpy + `axle_shared_free` →
  `Nullable::Some(own_ptr)`

```
shared_ptr = lower(inner_shared)
rc = axle_refcount_decrement(shared_ptr)   ; THIS is the drop of our reference
        │
   rc == 1 ?
   ┌────┴────┐
   │ yes     │ no (contended: another holder is still live)
   ▼         ▼
own_ptr =    ; no restore-increment — the reference is genuinely
libc::malloc   released; surviving holders free at their own scope exit
memcpy(own_ptr, shared_ptr)
axle_shared_free(shared_ptr)
   │         │
   ▼         ▼
Some(own_ptr) None
   └────┬────┘
        ▼
  phi own_ptr, null   (Nullable<own T> is an opaque pointer)
```

The decrement takes its `RefcountAtomicity` from the payload class's
thread-locality stamp (`hir_analyses::memory::thread_locality`), read at this node-less
site the same way the stamped nodes read theirs, so a
thread-local class takes the plain `load`/`sub`/`store` and **skips** the
last-drop `Acquire` fence, while an escaping class keeps the atomic shape —
the same promotion the stamped nodes get. `Nullable<own T>` is an opaque
pointer, so the merge is a single `phi` of `own_ptr` against `null`.

### Stack-promoted destructors

`HirStmtKind::StackDtor { class, ptr }` — frame-pop destructor for stack-promoted
user classes: a direct `<class>::__dtor(ptr)` call without `free` (the alloca is
reclaimed by the LLVM frame). A field-bearing stdlib collection (`HashMap`) is
stack-promoted and torn down through exactly this path — its synthesised `__dtor`
`FreeArray`s the internal buffers.

### Single owned-object drop

`HirStmtKind::DropOwnedObject { class_id, ptr, nullable }` — frees a single
owned heap object: the `unshare` recovery and any
`HeapOwned<class>` binding/field:

1. optional null-guard (when `nullable`)
2. the registered `<class>::__dtor(ptr)` (if any)
3. `libc::free(ptr)` at the raw base (no header offset, unlike `DropArray`)

### Trait-object drop — `hir_codegen/alloc/trait_drop.rs`

`HirStmtKind::DropTraitObject { trait_id, ptr, nullable }` — frees a `dyn Trait`
value whose concrete class is a run-time fact:

1. optional null-guard (when `nullable`)
2. load the object's leading `__type_id`
3. `switch` over `HirProgram::trait_impl_closure(trait_id)` — the same tag set
   the method dispatch and `is` tests read
4. each arm runs that class's `<class>::__dtor(ptr)` when it has one, then
   `libc::free(ptr)`; the default arm aborts through `axle_panic_msg`

**One switch per trait, not per release site.** Sema's blocking-phase
`shared_trait_destroy` synthesizes `__axle_trait_destroy$<Trait>(object)` whose
body is the single `DropTraitObject` this lowerer expands, and rewrites every
release site to a call of it. The function is null-safe on purpose, so a site
with a nullable operand calls it unguarded. `trait_drop::release` is the one
door: it calls the shared function when `trait_destroy_fns` names one and falls
back to the inline switch otherwise (the function's own body, and a compilation
that skipped the transform). A **generic trait** keeps the inline switch at its
sites: its release is written over its arguments, so one bare-typed function
cannot stand for every instantiation. A `FreeArray` / `ReclaimSlot` whose element
is a `dyn Trait` (`ArrayElementCleanup::TraitObject`) takes the same door once per
non-null slot.

### Enum payload drop — `stmt/drop_enum.rs`

`HirStmtKind::DropEnumPayload { local, enum_ty }` — tears down a payload-bearing
enum **local** at scope exit. The enum is an inline value-type union
(`{ tag, storage }`), so there is no allocation to free — only the owned
resources a variant's payload holds.

Codegen loads the tag, `switch`es on the discriminant, and in each variant block
that owns a field GEPs the variant struct off `storage`, loads the pointer-shaped
payload, and routes it to its teardown:

| Element type | Teardown |
|---|---|
| `string` | `axle_string_free` |
| `HeapOwned<User>` | class dtor-then-free |
| `Shared<T>` | `emit_refcount_dec_with_drop` (node-less, resolved via `refcount_atomicity`) |
| `Weak<T>` | `emit_weak_dec_slot` |
| dynamic `T[]` | `alloc::array_free::lower_free_array_ptr` (raw-pointer entry) |

Variants with no owning field fall through the switch default.

Every field teardown is wrapped in a `NullGuard`: a slot a `match` arm moved the
payload out of was cleared to null when the arm body started
(`expr::match_enum::clear_moved_payload_slots`, from the
`HirLocal::binder_owns_payload` stamp), and the tag still names that variant. The
release therefore reads the pointer and skips a slot the binder now owns.

Drop-insertion registers the local as a single value-owner
(`collectors::collect_owning_enums`), and a local moved into a payload is
marked `moved_out` (`MovedOutCollector`'s `EnumCtor` arm) — **except** a
strong-refcounted `Shared` payload, which is co-owned: `refcount_balance`
raises the matching `RefcountInc` at the `EnumCtor` and the source keeps its
own dec, so a `let b = a` alias / by-value pass / move-from-local frees each
resource exactly once.

The owning set is one classification, `HirType::enum_payload_drop`, which names
the release shape of each field (`StringFree`, `Object(class)`, `SharedDec`,
`WeakDec`, `DynArray`, or `None`). `HirType::enum_payload_owns_resource` is its
projection — "not `None`" — and is what the declaration gate
(`HirProgram::is_supported_enum_payload`) and the drop-insertion collector read;
codegen's `stmt/drop_enum.rs` reads the shape itself and matches it with no
wildcard. The owning shapes are `String`, `HeapOwned<User>`, `HeapShared`,
`HeapWeak`, and a **dynamic** `Array`.

### Weak reference operations

The three `Weak<T>` operations lower the strong ↔ weak boundary:

| Expression | Effect |
|---|---|
| `HirExprKind::Downgrade(inner)` | `axle_shared_downgrade(ptr)` — bump weak count, return pointer typed `Weak<T>` |
| `HirExprKind::UpgradeWeak(inner)` | `axle_weak_upgrade(ptr)` — CAS-loop bump strong count iff non-zero, return `Nullable::Some`/`None` |
| `HirExprKind::WeakDec(inner)` | `axle_weak_decrement(ptr)` — drop; decrement weak count, deallocate when both counts zero |

`WeakDec` is emitted as a scope-exit cleanup by `drop_insertion` for every
`Weak<T>` binding.

## Lifetime intrinsics

For `StackAlloc`s, `alloc/stack.rs` emits `@llvm.lifetime.start` right after
the alloca, in the entry block, and records the slot. `exit/clean.rs` emits
`@llvm.lifetime.end` on every function-exit terminator for each recorded slot.
Granularity is **function-scope**: a slot's marker pair spans the whole body
rather than the lexical scope of its binding, so LLVM does not stack-color
disjoint bindings into one slot as a scope-exact scheme would. Below the IR
pipeline floor (`-O0`, where `runs_ir_pipeline()` is false) neither marker is
emitted: the stack colourer that consumes them does not run there.

See [`../../optimization/lifetime-fn.md`](../../optimization/lifetime-fn.md).

## Null-pointer treatment

Axle treats the null address as **invalid**. Every dereference path either goes
through a sema-emitted null check or has been proven non-null upstream by
`nullable-narrowing` and the `HirType::is_nonnull_pointer` predicate (single
source of truth, shared between the param-side `nonnull` attribute and the
load-side `!nonnull` metadata).

For field loads the verdict is pre-stamped on `HirFieldExpr.load_attrs.nonnull`
by `hir_analyses::load_abi_attrs` so codegen never re-inspects `HirType` at
emit time. Codegen inherits LLVM's default policy: address `0` is undefined
behaviour and the optimiser is free to assume `nonnull` pointers stay non-null.

Consequence: we never set the function attribute `"null-pointer-is-valid"="true"`.
A null deref miscompiles by design — the compiler relies on sema's null
discipline to rule out the case before it reaches codegen.

## See also

- [`../memory.md`](../memory.md) — memory lowering overview
- [`allocation.md`](allocation.md) — allocation dispatch
- [`addressing.md`](addressing.md) — GEP emission
- [`../../../memory/tiers/shared-refcount.md`](../../../memory/tiers/shared-refcount.md) — refcount mechanics
- [`../../../memory/ownership/transitions.md`](../../../memory/ownership/transitions.md) — the `share` / `unshare` transitions
- [`../exceptions.md`](../exceptions.md) — cleanup on exception

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The two premises of the slot reclaim (the store does not read the released slot; the buffer was zeroed) are not checked where the reclaim is emitted | held by sema's contract, silent if broken: the IR stays well-formed and the program reads freed memory | a verifier over the `ReclaimSlot` node in `hir_passes`, beside `element_reclaim` and the `unzeroed_alloc` element gate, that refuses a store whose source reads the slot |
