# Dynamic arrays — `malloc<T>(n)` / `Free(arr)`

`malloc<T>(count : i64) : T[]` allocates a libc-backed contiguous
buffer of `count` `T` slots. It is the building block under every
pure-Axle collection (SwissTable `HashMap`, `ArrayList`, …) — fully
manual, fully predictable, no auto-promotion.

The liberation path is `libc::free(arr)`. For POD element types that
is the whole cleanup; for `Shared<U>` or destructor-bearing element
types a per-element walk runs first (see §"Element cleanup walk").
Whether a bare `free(arr)` alone is safe therefore depends on `T`.

## Surface syntax

```axle
let buf : i64[]    = malloc<i64>(16);     // contiguous 16 × i64 slot
let ks  : string[] = malloc<string>(64);  // 64 × i64 string handle
buf[0] = 42;
buf[1] = buf[0] * 2;
free(buf);                                // explicit, or auto at scope exit
```

`free(arr)` is also inserted automatically by
[`hir_passes::drop_insertion`](../../../../crates/2-sema/axle_sema/src/hir_passes/drop_insertion)
at scope exit for any local typed `HirType::Array { size: Dynamic, .. }`.
Static-size arrays (`i32[5]`) skip the auto-free — they live on the
stack and double-freeing a stack address corrupts the allocator.

## Element-type safety matrix

| `T` in `malloc<T>(n)`                | `arr[i] = x` | `free(arr)` | Notes |
|--------------------------------------|--------------|-------------|-------|
| `i8` / `i16` / `i32` / `i64` / `bool` / `char` | safe | safe | POD bytes, no inner ownership |
| `f32` / `f64`                        | safe | safe | POD bytes |
| `string` (a local `string[]` this scope allocated and fills with fresh payloads) | safe | walk `axle_string_free`s each non-null slot before `libc::free(arr)` | Upgraded by `ffi_string_ownership::array_elems` when the four conditions below hold; `HirStmtKind::FreeArray { element_cleanup: FreeString }` |
| `string` (any other plain user `string[]`) | safe | safe **against a double free**, and it leaks the payloads | the array is *borrowed*: its slots may hold literals, borrows, or payloads a container now owns, so no per-slot cleanup |
| `string` (a collection's stamped backing `string[]`) | safe | walk `axle_string_free`s each non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::FreeString }` ; owned elements freed once, no leak |
| `Shared<MyClass>` (`HeapShared<T>`)  | `RefcountInc(new)` on every store (co-own); a displaced live referent is not dec'd — a fresh slot is null (`zero_data`), an overwrite in user code conservatively leaks it, and a collection mutator reclaims it via `ReclaimSlot` | walk decrements each non-null slot ; on the last-strong drop it runs U's destructor (when U has one registered) then `axle_shared_free(slot)`, before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec(class) }` ; no leak at teardown |
| `User<MyClass>` (`new`-allocated, not `shared`) with a `drop()` | copy of the incoming handle; a displaced slot is not dropped at the store (conservative leak, memory-safe) | walk calls `<class>::__dtor(slot)` + `libc::free(slot)` per non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::DtorThenFree(class) }` ; no leak at teardown |
| Pointer / `ptr<T>` / opaque handles  | safe | safe | The array owns the handle bytes, not what they point at |

A `string` value is a single pointer to a length-prefixed,
NUL-terminated UTF-8 payload (the `i64` byte length lives at `ptr - 8`;
see [`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md)
§"String representation"); there is no per-value refcount. A `string[]`
slot stores only that pointer — the array owns the handle bytes, not the
payload.

Whether the array *also* owns the payloads is a sema stamp. A **plain
user `string[]`** (a local, a non-generic field) is *borrowed*: its
elements may be literals, borrows, or aliased into another owner, so the
array's `free` releases the buffer and never the strings — storing the
same pointer in two such arrays and freeing both does **not** double-free.
A **collection's backing `string[]`** (`HashMap<string, _>.keys`,
`HashMap<_, string>.values`, `ArrayList<string>.data`,
`HashSet<string>.keys`) is *owned*: each element is moved in and belongs
to the instance, so the synthesised destructor frees each live slot via
`axle_string_free` (see the `FreeString` leaf below). The distinction is a
per-instance stamp (`HirProgram::owned_string_array_fields`) posted at
generic instantiation for a monomorphised `T[] → string[]` field —
`hir_builder::stdlib_class::instantiate` sets it, `synth_dtor` reads it.

Say which way *borrowed* runs, because it runs both ways: it protects against
a double free, and it **leaks** whenever the elements were heap strings nobody
else owned. That leak is why a third case now sits between the two — a local
`string[]` **this scope allocated and filled with fresh payloads** does walk
its slots. `hir_analyses::ffi_string_ownership::array_elems` upgrades its
release when four things hold: the buffer came from a `malloc<string>(n)` here
(never an alias — a container's rehash binds `let oldKeys = self.keys` and
moves the payloads on), every store is a fresh producer or a literal *whose own
value is discarded*, the array itself is never handed to a callee, and no
element read reaches a retaining position — *including being bound to a
`string` local*, which is how a rehash launders its elements before moving
them. Anything unproven keeps the bare free, so the failure direction stays
"leaks" rather than "double-frees".

The qualifier on the store is the one that is easy to miss: an assignment is an
expression, and its value is the pointer it just parked in the slot. Written as
a block's tail — `fn f() : string { let pool = malloc<string>(4); pool[0] =
I64::toString(n) }` — that pointer is also the caller's, and the per-slot walk
frees it out from under them. Only a store in *statement* position, whose value
goes nowhere, clears the condition.

It was worth 157.9 MB: a function filling a local `string[]` with
`I64::toString(i)` and abandoning it held 4.8 MB of RSS at 100 x 1 000 strings
and 157.9 MB at 5 000 x 1 000 (at `-O0`; `-O3` deletes the dead allocation and
the number vanishes). Both are ~1.8 MB now, flat in the iteration count.

`axle_string_free` is safe on a literal (it no-ops on the static
length-tag at `ptr - 8`, `axle_runtime::marshal`), so freeing a stored
literal key is a no-op, not a crash. The SwissTable rehash stays sound
because it is a *move*: `__rehashInto` copies each key/value slot old →
new (an `Index`-valued store, never re-owned) and the old buffer is freed
**bare** — a `DropArray` / `FreeArray(None)` with no per-slot walk — so
each payload lives in exactly one buffer, and only the current
`self.keys` / `self.values` / `self.data` buffer frees its slots at
collection drop.

## Bounds safety

Index bounds enforcement is split by array kind :

- **Statically-sized `T[N]`** (inline arrays, e.g. `i32[5]`) carry a sema-stamped `BoundsCheckPolicy` on each `arr[i]`. When sema's bounds pass proves `0 ≤ idx < N` against the live range scope it stamps `Elided` and codegen emits the bare GEP. When the index is unprovable, the policy stays `Checked` and codegen emits a single unsigned compare `icmp uge idx, N` that traps through `axle_panic_oob(idx, N)` (`axle_common::abi::symbol::PANIC_OOB`) before the GEP. The guard is in `axle_codegen::hir_codegen::mem::index`.
- **Heap buffers** (`malloc<T>(N)`) and **dynamic `T[]`** carry a 16-byte `[ i64 capacity | i64 length ]` header (`axle_common::limits::ARRAY_HEADER_SIZE`) written by `malloc<T>(n)` codegen (`axle_codegen::hir_codegen::mem::malloc_array`); the pointer handed to user code points **past** it, so indexing and SIMD loads address element 0 directly and `free` recovers the libc base at `ptr + ARRAY_CAP_OFFSET`. A `Checked` index into a dynamic `T[]` guards against the `length` loaded at `ptr - 8` (stamped `!invariant.load`, so it hoists out of loops), trapping through `axle_panic_oob(idx, len)` on `idx ≥ len`. A const-count buffer (`malloc<T>(N)` with literal `N`, carried on `HirLocal::static_buf_count`) guards against the compile-time `N` instead — LLVM's SCEV can drop that one in a `for i { buf[i] }` loop. Which of the two a given access uses is **stamped**, not re-derived: `hir_analyses::len_source` folds the local's count into the access's `HirLenSource`, where it outranks `Header`, and codegen reads only that field. The guard is in `axle_codegen::hir_codegen::mem::index::gep`. SIMD `i8x16.load` is `Elided` (intentionally unchecked).

## Element cleanup walk

For element types that carry ownership (`HeapShared<U>`, a user class with a `drop()`, or an owned collection `string`), the cleanup is a `HirStmtKind::FreeArray { ptr, element_cleanup }`, where `element_cleanup : ArrayElementCleanup` is `RefcountDec(class)`, `DtorThenFree(class)`, `FreeString`, or `None`. A local `T[]`'s scope-exit cleanup is emitted by `hir_passes::drop_insertion`; an owned collection field's cleanup is emitted by the synthesised destructor (`hir_builder::synth_dtor`). The walk reads the element count from the `[ capacity | length ]` header (`length` at `ptr - 8`) and, after the per-slot work, frees the buffer at its base `ptr + ARRAY_CAP_OFFSET` (the header start, not the user pointer). The tier is only known at runtime — an owned `T[]` field/local may hold either a libc or an mmap'd huge buffer — so the free reads the capacity, recomputes the exact allocation byte size (`count * sizeof(T) + header`, the alloc formula), and routes through `__axle_runtime_huge_free(base, n)`, which `munmap`s when `n ≥ HUGE_PAGE_MIN_BYTES` and `libc::free`s otherwise. The capacity slot **is** that base: `limits.rs` pins `ARRAY_HEADER_SIZE == -ARRAY_CAP_OFFSET` with a `const _` assert, so the load reads through `base` under one name rather than re-deriving the same address from the user pointer. For the non-`None` shapes codegen lowers a slot-iteration walk before the buffer free :

```llvm
for i in 0..len(arr) {
    let elem = arr[i]
    if elem != null {
        ; RefcountDec(class) — axle_refcount_decrement(elem); on the
        ;   strong-count == 1 branch: <class>::__dtor(elem) if registered,
        ;   then axle_shared_free(elem)
        ; DtorThenFree(class) — <class>::__dtor(elem) if registered, then
        ;   libc::free(elem)
        ; FreeString — axle_string_free(elem) (no dtor branch; a string
        ;   carries no destructor and no refcount header)
    }
}
libc::free(arr)
```

`axle_shared_free` only releases the block — it never invokes a user destructor — so the `RefcountDec` walk calls U's dtor itself on the last-strong drop, mirroring the single-object `alloc::refcount::emit_dec_is_last` path. The one classifier `ArrayElementCleanup::classify` (shared by `Walker::classify_array_element` in `hir_passes::drop_insertion` and `synth_dtor::owned_field_cleanup`) decides the shape : `HeapShared<U>` → `RefcountDec(class)` ; a class with a registered destructor → `DtorThenFree(class)` ; a `string` → `FreeString` **only** when the caller passes `StringElemOwnership::Owned` (a collection's stamped backing field), else `None` ; everything else → `None`. The ownership argument is the gate that keeps a borrowed local `string[]` from freeing elements it does not own. A `FreeString` walk is null-safe over unwritten capacity: the collection's `malloc<string>` buffer is zeroed at allocation (`hir_analyses::alloc_routing` stamps `zero_data` for a `string` element), so every slot past the logical length reads null and is skipped.

The **same** per-slot emitters (`emit_free_string_slot` / `emit_refcount_dec_with_drop` / `emit_dtor_then_free`) and the **same** `ArrayElementCleanup` dispositions drive a single-slot reclaim, `HirStmtKind::ReclaimSlot { place, cleanup }` — one iteration of the walk (load `place`, null-skip, apply `cleanup`) with no loop. A collection mutator that overwrites an owned slot (`HashMap.put` over an existing key, an insert reusing a `remove` tombstone) carries a `ReclaimSlot` inserted before the store by `instantiate::element_reclaim::insert_reclaim_and_mark_moves`, dropping the displaced element so it is not leaked. Codegen lowers it in `hir_codegen::mem::reclaim_slot`; the disposition is stamped by sema (CONV-001), never re-derived.

## Refcount on element assignment

`arr[i] = x` for a `Shared<U>` element is **co-ownership** : `hir_passes::refcount_balance` (`Walker::balance_assign`) prepends a `RefcountInc(x)` before the store, matched by the container's per-element `FreeArray { RefcountDec }` at teardown — the source keeps its own scope-exit dec (co-own, not a move), so N stores of one `Shared` raise the count by N and the N slot decs plus the source dec bring it to zero exactly once. The OLD slot referent is **not** dec'd at the store : an owning-element buffer is zero-initialised (`zero_data`), so a fresh slot is null, and overwriting an already-initialised slot in user code conservatively leaks the prior referent (memory-safe, never a double-free). Inside a generic collection mutator the overwrite *is* reclaimed — `instantiate::element_reclaim::insert_reclaim_and_mark_moves` drops the displaced element via `HirStmtKind::ReclaimSlot` before the store (see §"Element cleanup walk").

## Aliasing — `let a = b` on a dynamic array

`hir_passes::drop_insertion` resolves the init expression of every `let` through the shared `OriginMap`. When the resolved origin matches an already-tracked binding, the new binding is registered as an alias and does not receive its own cleanup ; a single `libc::free(arr)` fires at scope exit, regardless of how many local names refer to the buffer.

```axle
let buf : i64[] = malloc<i64>(16)
let alias : i64[] = buf
// Single `Free(...)` emitted at scope exit, attributed to the
// origin of `malloc<i64>(16)`. `buf` and `alias` are sibling views.
```

## Reassignment without double-free

The alias collapse above keys on the `let` initialiser; a later
**reassignment** `a = c` between two owned-array locals needs a separate
guard. Without it, both `a` and `c` stay registered for a scope-exit
`free`, but after the store they hold the *same* buffer — `a`'s free
releases `c`'s buffer, then `c`'s free releases it again (double-free).

`drop_insertion` tracks every owned-array local in `owned_array_locals`.
On any `Assign` node — top-level or nested inside a larger expression —
whose target is an owned-array local and whose RHS peels to another
owned-array local, `defuse_realiased_assigns` *deregisters* the target's
scope-exit free through `deregister_cleanup`. The source remains the
canonical owner and frees the shared buffer exactly once; the target's
previous backing becomes unreachable and leaks — memory-safe, and
inherent to reassigning without an explicit `free()` (the same shape as
`a = malloc()` overwriting a live pointer).

```axle
let buf : i64[] = malloc<i64>(16)
buf = malloc<i64>(32)    // old 16-elem buffer leaks; no double-free at exit
```

## Owned `T[]` *fields* — synthesised destructor

`drop_insertion` frees dynamic-array **locals**, never a class's own
fields. A class that stores `T[]` (or `Shared<U>`) fields and declares
no explicit `drop()` would therefore leak those buffers when an
instance is destroyed. `hir_builder::synth_dtor` closes that gap: for
every such class it appends a `Destructor`-kind `HirFunction` whose
body frees each owned field, in reverse declaration order — a
`HirStmtKind::FreeArray { ptr: self.field, element_cleanup }` per `T[]`
field (reusing the same element classification as the local-cleanup
walk), a `RefcountDec` per `Shared<U>` field, a null-guarded
`DropOwnedObject { nullable: true }` per single-object `HeapOwned<U>`
field (`<U>::__dtor` then `free` when `U` has a dtor, else a bare null-safe
`Free`), and a `WeakDec` per `Weak<U>` field. The receiver crosses the
ABI as a pointer (typed `HirType::heap_owned_class`), like every method,
so the StackDtor / refcount-drop call sites can pass the object pointer.
Multi-level inheritance is handled by chaining: each dtor releases its
class's own flattened-layout fields, then tail-invokes the nearest
ancestor dtor (`StackDtor`, dtor-only) — a POD subclass of a
dtor-bearing base still gets a chain-only dtor. A class with an explicit
destructor keeps its user body (the registry allows one dtor per class;
the explicit body owns its own field cleanup), with the base-chain
statement appended as its tail. The pass runs after the naming table is
frozen — the appended function takes a fresh `FunctionId`, shifting no
existing id. A generic template (`type_params` non-empty) is skipped —
only its monomorphised instantiations get dtors. **Stdlib handle
classes** (whose `new` returns an opaque FFI handle, so a synthesised
dtor would never be invoked from user code) remain the one genuine gap —
see `.claude/roadmap/remaining.md`.

## Inline `T[N]` stored into a `T[]` slot — the header routing

A dynamic `T[]` slot (a class field, or any place a `FreeArray` /
`DropArray` releases) assumes the `[ capacity | length ]` header: its
free base is `ptr - ARRAY_HEADER_SIZE` and a `Checked` index reads the
length at `ptr - 8`. A **local** `let x : T[] = T[N]` is safe because
`promote_array_size` demotes the binding to the headerless `HeapOwned<T>`
form, whose scope-exit `DropArray` frees at `ptr` (no header). A **field**
is never demoted — `self.buf = i32[200]` stores the inline constructor's
value into a genuine `T[]` slot.

An inline `T[N]` is otherwise headerless, and for a small / byte-replicable
fill it is *stack-promoted* (an `alloca` that also dangles once the
constructor frame pops). Freeing such a buffer as if headered
(`ptr - 16`) corrupts the heap. So `hir_builder` stamps
`HirExprKind::ArrayRepeat.headered = true` when the constructor flows into
a dynamic `T[]` slot (`hir_builder::expr::assignment::lower_rhs_for_slot`
→ `collections::array_repeat_headered`). A `headered` `ArrayRepeat`:

- skips stack promotion in `hir_builder` (always heap),
- routes to `HirAllocStrategy::LibcMalloc` in `alloc_routing`
  (`decide_array_repeat`) — never stack / calloc (a headered constructor-flow
  repeat is a bounded libc buffer); `FreeArray` is tier-agnostic regardless —
  it reads the `[capacity|length]` header and dispatches the matching free
  (see below), and
- lays out the `[ capacity | length ]` header in codegen exactly like
  `malloc<T>(n)` (`aggregates::array::array_repeat` reuses
  `mem::malloc_array`), returning the user pointer past the header.

The allocation base and the field's `FreeArray` base then match. A bare
inline `[a, b, c]` literal (`ArrayInit`) is a distinct shape and is not
routed here — fill a `T[]` field with `malloc<T>(n)`.

## Why not `axle_arena_allocate` for the buffer?

Dynamic arrays from `malloc<T>(n)` are usually long-lived —
collection backing buffers that survive across many function calls.
The arena's per-function reset would free the buffer the moment the
constructor returns. A `Shared<T[]>` (refcounted array wrapper)
alternative is rejected because it doubles the allocation count
(header for the array + header for each refcounted element) and makes
the dec-path recursive. Plain `malloc<T>(n)` + explicit / auto
`free(arr)` is the simplest contract that maps cleanly to libc and
lets the collection author own the memory lifecycle explicitly.

## See also

- [`heap.md`](heap.md) — owned `new T(...)` allocations (single-object cousin)
- [`shared-refcount.md`](shared-refcount.md) — what `Shared<T>` is and the refcount header the per-element walk decrements
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructor invocation contract used by the `DtorThenFree` array-element walk
