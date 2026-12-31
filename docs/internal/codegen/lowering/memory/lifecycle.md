# Memory lifecycle — the release side: free paths, drops and the null discipline

**What.** How each owned resource is released: array buffers, single objects, trait objects, enum payloads, stack-promoted destructors and the slot reclaim of an owned collection. Also the lifetime markers on stack slots and the null discipline the releases rely on.

**Why.** Every allocation must be released exactly once, through the allocator that made it. A release through the wrong allocator, or twice, is a crash that can surface far from its cause.

**How.** Sema decides the tier and the release shape, and stamps them. `axle_codegen_lowering/src/alloc/` and `axle_codegen_lowering/src/mem/` emit the matching free or cleanup sequence. The bulk operations, the ownership transitions, the array layout and the length source each have their own page, linked below.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Free and drop statements | `alloc/free.rs` | `lower_drop_owned_object`, `lower_drop_array` |
| Array of owned elements | `alloc/array_free.rs` | `lower_free_array` |
| Destructor call | `alloc/dtor.rs` | `emit_if_any` |
| Refcount up and down | `alloc/refcount/` | `refcount_inc`, `refcount_dec` |

## The release kinds

| Statement or expression | Lowering | Releases |
|---|---|---|
| `HirStmtKind::Free(ptr)` | `alloc/free.rs` | a buffer, through the tier the release site must discover |
| `HirStmtKind::DropArray { ptr, has_header, free_size }` | `alloc/array_free.rs` | a POD or value buffer, through the stamped tier |
| `HirStmtKind::FreeArray { ptr, element_cleanup }` | `alloc/array_free.rs` | a buffer of elements, each cleaned, then the buffer |
| `HirStmtKind::DropOwnedObject { class_id, ptr, nullable }` | `alloc/free.rs`, `lower_drop_owned_object` | one heap object: destructor, then `free` |
| `HirStmtKind::DropTraitObject { trait_id, ptr, nullable }` | `alloc/trait_drop.rs` | a `Trait` value, dispatched on its concrete class |
| `HirStmtKind::DropEnumPayload { storage, enum_ty }` | `stmt/drop_enum.rs` | the owned fields of a payload-bearing enum binding |
| `HirStmtKind::StackDtor { class, ptr }` | `stmt/cleanup.rs`, `lower_stack_dtor` | a destructor on a stack-promoted object, no `free` |
| `HirStmtKind::ReclaimSlot { place, cleanup }` | `mem/reclaim_slot.rs` | the displaced element of an owned slot, before it is overwritten |

Every row is a statement that drop insertion placed. Codegen reads the variant and
its stamps, and never recomputes the release shape from the type.

## The life of a release

```text
scope exit (or an explicit release)
   │
   ├─ owned T[] ───────► DropArray / FreeArray ─► element walk (FreeArray) ─► buffer free
   ├─ owned object ────► DropOwnedObject ───────► __dtor (if any) ───────────► libc free
   ├─ Trait ───────► DropTraitObject ───────► switch on __type_id ──────► __dtor + free
   ├─ enum local ──────► DropEnumPayload ───────► switch on tag ───────────► per-field teardown
   ├─ stack object ────► StackDtor ─────────────► __dtor (frame reclaims the slot)
   └─ Shared / Weak ───► refcount / weak dec ───► see transitions.md
```

## Array buffers — `alloc/array_free.rs`

Every dynamic-array backing buffer is released through one tier-correct emitter,
`tier_resolver::emit_buffer_free(cg, base, free_size)`, the free-side mirror of
`resolve_tier`.

Its parameters:

- `base` — the real allocation base. The caller has already stepped back over the header.
- `free_size: Option<u64>` — the sema-stamped tier. Codegen does not recompute the tier from a size (CONV-001).
  - `Some(n)` — the mapped huge tier: `__axle_runtime_huge_free(base, n)`.
  - `None` — the libc tier: `free(base)`.

### The element walk

A `FreeArray` with a cleanup walks the slots, then frees the buffer once:

```text
for i in 0 .. length            ; length read from the header
    slot = load buf[i]
    if slot == null: continue   ; sparse capacity
    run the element cleanup
free_dynamic_array_buffer(base)        ; __axle_runtime_huge_free
```

The walk is signed on purpose. Its length comes from the heap header, so a signed
compare ends it at once on a corrupted header. The rule and its exception are on
[`../loops.md`](../loops.md#the-headers-compare-carries-a-signedness-and-it-is-a-decision).

### The per-slot cleanup

`ArrayElementCleanup` selects the per-slot shape:

| Tag | Element | Per-slot emission |
|---|---|---|
| `None` | a plain value | a single `free(ptr)` |
| `RefcountDec(class)` | `Shared<U>` | `axle_refcount_decrement(slot)`. On the last drop, `U`'s destructor (when `class` has one), then `axle_shared_free(slot)` |
| `DtorThenFree(class)` | a heap class, with or without `drop()` | `<class>::__dtor(slot)` when the class has one, then `free(slot)` |
| `FreeString` | an owned `string` | `axle_string_free(slot)`. Safe on a literal and on a zeroed null slot |
| `WeakDec` | a non-owning `Weak<U>` | `axle_weak_decrement(slot)`, never a strong release |
| `TraitObject(trait)` | a `Trait` | the trait-object release, once per non-null slot |
| `ValueDtor(struct)` | a struct whose fields hold storage | `<struct>::__dtor` on the slot's address. The walk steps by the struct's size and neither loads nor null-tests the slot |
| `FreeBuffer` | an inner buffer of a `T[][]` | `emit_free_buffer_slot`: the base at `slot − ARRAY_HEADER_SIZE` (`dynamic_array_alloc_base`), then the same tier-dispatching free the outer buffer takes, typed by the element. No inner walk: the arm is named only when the inner slots owe nothing. `ReclaimSlot` calls the same emitter on a displaced slot, and a machine frame's array thunk reaches it through `lower_free_array_ptr` |
| `CancelTask` | a `Future<T>` | `axle_coro_cancel(handle)`, the call a named handle is given up by (`stmt/cleanup.rs::emit_cancel_task`). The slot is a number: neither loaded as a pointer nor null-tested |

The walk and the buffer free end in `free_dynamic_array_buffer`, which calls `__axle_runtime_huge_free(base, n)` for every element type with sized array storage, and falls back to `emit_buffer_free(base, None)` otherwise. The runtime ignores `n`: it unmaps a block it has a mapping record for (`mmap_registry`, Linux) and calls `free` otherwise, so a field or local `T[]` releases through the allocator that made it, libc or huge.

`n` is the byte total recomputed from the `[capacity | length]` header only when the build reports release sizes (`ReleaseSize::Reported`), and constant zero otherwise.

`emit_buffer_free` serves `DropArray`, a `Free` that is not a dynamic `T[]`, and the
fallback for an element type with no sized array storage.

The recomputation (`array_total_bytes` with `CountBound::HeaderRoundTrip`) is a bare multiply and add, with no overflow guard. A capacity sits in a header only because a completed allocation computed the same total with the same formula and trapped rather than wrapped.

Guarding the way back would check a value the program cannot hold, at the cost of an overflow check and a panic block at each site.

### The three entry points

| Statement | Element cleanup | Lowering |
|---|---|---|
| `Free(ptr)` | none | a dynamic `T[]` operand takes the header-reading, tier-dispatching path, because the tier is not knowable at the release site. Anything else is `emit_buffer_free(base, None)` |
| `DropArray { ptr, has_header, free_size }` | none | the stamped tier. `has_header` says whether the base is `ptr − ARRAY_HEADER_SIZE` |
| `FreeArray { ptr, element_cleanup: Some(_) }` | yes | the per-slot walk, then the tier-dispatching free |

`FreeArray`, `DropArray` and `Free` of a `T[]` open a null guard before reading the header
(`array_free::null_guard_labels`), since a never-set or already-released field is null.

`Free`, `DropOwnedObject` and `DropTraitObject` refuse an operand that names an inlined
field (`read::place::refuse_inlined_release`) with a typed internal error: sema deletes
every release over a sub-object, so one reaching the lowerer is a fault upstream.

### Tier resolver safety

`resolve_tier` refuses the storage-only strategies (`StackAlloca`, `ArenaBump`,
`StdlibFfiHandle`) with a typed internal error. Those strategies own no runtime
buffer symbol, and they must never reach a heap-buffer free site.

## Single owned object — `DropOwnedObject`

1. An optional null guard, when `nullable`.
2. The registered `<class>::__dtor(ptr)`, when the class has one.
3. `free(ptr)` at the raw base. Unlike `DropArray`, there is no header offset.

## Trait objects — `alloc/trait_drop.rs`

`DropTraitObject` frees a `Trait` value whose concrete class is known only at run time.

1. An optional null guard, when `nullable`.
2. Load the object's leading `__type_id`.
3. A switch over `HirProgram::trait_impl_closure(trait_id)`, the same tag set that
   method dispatch and `is` tests read.
4. Each arm runs that class's `__dtor` when it has one, then `free`. The default
   arm aborts through `axle_panic_msg`.

Sema's `shared_trait_destroy` synthesises one shared release function per trait, recorded in `HirProgram::trait_destroy_fns` and stamped `HirFunction::trait_release_body = Dispatcher`. Every release site calls it, so the switch exists once per trait and not once per site.

The `DropTraitObject` in a function stamped `Dispatcher` lowers as the switch itself, read off the function (`read::function::is_trait_release_dispatcher`). `trait_drop::release` is the one door. It calls the shared function when one is recorded, and falls back to the inline switch otherwise.

A generic trait keeps the inline switch at its sites, because its release is written over its arguments, and one bare-typed function cannot stand for every instantiation.

## Enum payloads — `stmt/drop_enum.rs`

`DropEnumPayload` tears down a payload-bearing enum local at scope exit. The enum
is an inline value-type union (`{ tag, storage }`), so there is no allocation to
free. Only the owned resources its variants hold are released.

Sema decides what each variant releases, and codegen transcribes it:

```text
 hir_analyses::enum_teardown            stmt/drop_enum.rs
 ┌───────────────────────────┐          ┌────────────────────────────────────┐
 │ enum Bag { Empty,         │          │ load tag ──► switch                │
 │            Of(i32, N[]) } │ stamps   │   ├─ 1: field 1 ─► null? ─► release│
 │                           ├─────────►│   └─ any other: nothing owed       │
 │ variant 1, field 1:       │ enum_    └────────────────────────────────────┘
 │   Array(DtorThenFree(N))  │ teardowns
 └───────────────────────────┘
```

In each variant it lists, codegen GEPs the variant struct off `storage`, loads the
pointer, and routes it by the stamped `ReleaseShape`:

| Payload | `ReleaseShape` | Teardown |
|---|---|---|
| `string` | `String` | `axle_string_free` |
| a class object | `Object(class)` | class destructor, then `free` |
| `Shared<T>` | `Shared(class)` | `emit_refcount_dec_with_drop`, with the atomicity of the class |
| `Weak<T>` | `Weak` | `emit_weak_dec_slot` |
| dynamic `T[]` | `Array(slots)` | `alloc::array_free::lower_free_array_ptr`, with what each slot is owed |

Variants with no owning field fall through the switch's default.

Every field teardown sits behind a null guard. A `match` arm that moved a payload
out clears the slot to null when the arm body starts (`clear_moved_payload_slots`,
from the `HirLocal::binder_owns_payload` stamp), and the tag still names that
variant. The release therefore reads the pointer and skips a slot the binder
owns.

The operand is a `ReleasedStorage`, never a value: codegen reads the tag and the fields where they are, in the slot of a local or, in a function cut as a machine, in the field of the frame that replaced it. `DropClosureEnv` names its binding the same way.

An enum held in a class field is therefore released through a bound copy of the field, which sema emits in the holder's synthesised destructor and for the value a store displaces ([`../../../memory/runtime/synthesised-destructors.md`](../../../memory/runtime/synthesised-destructors.md#an-enum-field)); the lowering is the same one, and sema decides whether the field is released at all.

The owning payloads are one classification, `HirType::enum_payload_release`.
`enum_payload_owns_resource` is its projection, "some shape", which the declaration
gate and the drop-insertion collector read. An enum that owns a payload and has no
stamped teardown is an internal error, never a release that frees nothing.

## Stack-promoted destructors

`StackDtor { class, ptr }` runs at frame pop for a stack-promoted user class. It is
a direct `<class>::__dtor(ptr)` call with no `free`, because LLVM reclaims the
alloca with the frame. A field-bearing stdlib collection such as `HashMap` is
promoted and torn down through this path. Its synthesised `__dtor` frees its
internal buffers through `FreeArray`.

## Slot reclaim — `mem/reclaim_slot.rs`

`ReclaimSlot { place, cleanup }` releases the displaced element of one owned
collection slot, before a mutator overwrites it. Sema stamps the node ahead of a
`self.<arr>[slot] = elem` store. `place` is the `receiver[idx]` read of the slot
being overwritten, and it carries the store's signedness and bounds policy.

Codegen loads the current value and skips a null slot, the same null skip the `FreeArray` walk applies over sparse capacity.

It then dispatches on the stamped `ArrayElementCleanup` through the per-slot emitters: `emit_free_string_slot`, `emit_refcount_dec_with_drop`, `emit_dtor_then_free`, and `trait_drop::release` for a `Trait` slot. The current block continues at `reclaim.cont`, so the following store lowers into a live block.

This is one iteration of the element walk, without the loop.

A `ValueDtor` slot is addressed, not loaded: the struct's destructor runs on the
address the store is about to write, with no null skip to open.

### The two premises

Releasing a slot before the store that refills it is safe only if two facts hold.
Neither is checked in `mem/reclaim_slot.rs`, and both are sema's:

- The store's source does not read the slot. `element_reclaim` mints a
  `ReclaimSlot` only for a store whose source is a bare parameter, a value already
  on the stack that names no memory. The source-spelled `releaseSlot(arr, i)` pairs
  the reclaim with a store of the empty value, which reads nothing either.
- An unwritten capacity cell reads null. The null skip keeps a walk over sparse
  capacity from tearing down whatever the allocator left there. The buffer must be
  zeroed. A `new T[n]` is `DataInit::Zeroed` by default, and the one pass that relaxes
  it, `unzeroed_alloc`, refuses any element that is not a plain scalar.

If either premise breaks, the IR stays well formed and the program reads freed memory.

## Lifetime markers on stack slots

`alloc/stack.rs` (`entry_slot`) emits `@llvm.lifetime.start` right after a stack
alloca, in the entry block, and records the slot. `exit/clean.rs` emits
`@llvm.lifetime.end` on every function exit for each recorded slot.

The granularity is the function. A slot's start and end span the whole body, not
the lexical scope of its binding, so LLVM's stack colouring cannot share one slot
between disjoint bindings. The markers are emitted only when the IR pipeline runs
(`runs_ir_pipeline`, true from `-O1`). The colourer that reads them does not run at
`-O0`, so the markers would be dead there.

See [`../../optimization/lifetime-fn.md`](../../optimization/lifetime-fn.md).

## Null discipline

Axle treats the null address as invalid. Every dereference either goes through a
sema-emitted null check, or has been proven non-null upstream by nullable narrowing
and `HirType::is_nonnull_pointer`. That predicate is the one source of truth, shared
by the `nonnull` parameter attribute and the `!nonnull` load metadata.

For field loads the verdict is stamped on `HirFieldExpr.load_attrs.nonnull` by
`hir_analyses::abi::load_abi_attrs`. Codegen does not inspect the type at emit time.

Beyond that, codegen takes LLVM's default: address `0` is undefined, and the optimiser
may assume a `nonnull` pointer stays non-null. The function attribute
`"null-pointer-is-valid"` is never set. A null dereference therefore miscompiles by
design, and sema's null discipline is what rules that case out.

## Reading the code

| Question | Where |
|---|---|
| Buffer release and tier | `alloc/tier_resolver.rs`, `emit_buffer_free` |
| Element walk and per-slot cleanup | `alloc/array_free.rs` |
| Single object | `alloc/free.rs`, `lower_drop_owned_object` |
| Trait objects | `alloc/trait_drop.rs`, `release` |
| Enum payloads | `stmt/drop_enum.rs` |
| Stack destructor | `stmt/cleanup.rs`, `lower_stack_dtor` |
| Slot reclaim | `mem/reclaim_slot.rs` |
| Lifetime markers | `alloc/stack.rs`, `exit/clean.rs` |

Guard: `crates/6-tools/axle_cli/tests/integration/drop_destructors.rs`, `payload_binder_move_ir.rs` and `alloc_balanced.rs`.

## See also

- [`array-layout.md`](array-layout.md) — the header the free walk reads
- [`transitions.md`](transitions.md) — `Shared` and `Weak` releases, and the `share` and `unshare` transitions
- [`address-of.md`](address-of.md) — the `Shared<T>` payload view the releases dereference
- [`../bulk-idioms.md`](../bulk-idioms.md) — the bulk memset and memcpy operations
- [`../scope-exit.md`](../scope-exit.md) — when the releases run on each exit edge
- [`../exceptions.md`](../exceptions.md) — releases on an exception edge
- [`../../../memory/runtime/destructors.md`](../../../memory/runtime/destructors.md) — the teardown order

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| The two premises of the slot reclaim (the store does not read the released slot; the buffer was zeroed) are not checked where the reclaim is emitted | sema's contract. If broken, the IR stays well formed and the program reads freed memory | a verifier over the `ReclaimSlot` node in `hir_passes`, beside `element_reclaim` and the `unzeroed_alloc` element gate, that refuses a store whose source reads the slot |
