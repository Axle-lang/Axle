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
[`hir_passes::drop_insertion`](../../../crates/axle_sema/src/hir_passes/drop_insertion)
at scope exit for any local typed `HirType::Array { size: Dynamic, .. }`.
Static-size arrays (`i32[5]`) skip the auto-free — they live on the
stack and double-freeing a stack address corrupts the allocator.

## Element-type safety matrix

| `T` in `malloc<T>(n)`                | `arr[i] = x` | `free(arr)` | Notes |
|--------------------------------------|--------------|-------------|-------|
| `i8` / `i16` / `i32` / `i64` / `bool` / `char` | safe | safe | POD bytes, no inner ownership |
| `f32` / `f64`                        | safe | safe | POD bytes |
| `string`                             | safe | safe | a slot holds the `string` pointer, not the bytes it points at — no refcount, no per-slot cleanup |
| `Shared<MyClass>` (`HeapShared<T>`)  | `RefcountInc(new)` / `RefcountDec(old)` on every store | walk decrements each non-null slot ; on the last-strong drop it runs U's destructor (when U has one registered) then `axle_shared_free(slot)`, before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec(class) }` ; no leak |
| `User<MyClass>` (`new`-allocated, not `shared`) with a `drop()` | dtor on overwritten slot, copy of incoming handle | walk calls `<class>::__dtor(slot)` + `libc::free(slot)` per non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::DtorThenFree(class) }` ; no leak |
| Pointer / `ptr<T>` / opaque handles  | safe | safe | The array owns the handle bytes, not what they point at |

`string` sits in the safe column because of how Axle represents the
type. A `string` value is a single pointer to a length-prefixed,
NUL-terminated UTF-8 payload (the `i64` byte length lives at `ptr - 8`;
see [`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md)
§"String representation"); there is no per-value refcount. A `string[]`
slot stores only that pointer — the array owns the handle bytes, not the
payload — so the array's `free` releases the buffer and never the
strings. A string's own bytes are released elsewhere: a literal is a
constant global that outlives the process, and an owned runtime string is
freed by its binding's `StringFree` cleanup, not by the array. Storing
the same pointer in two `string[]` slots and freeing both arrays
therefore does **not** double-free anything. This is the property that
lets the SwissTable `HashMap<i64, string>` / `HashMap<string, i64>`
rehash by re-`free`-ing the old buffers.

## Bounds safety

Index bounds enforcement is split by array kind :

- **Statically-sized `T[N]`** (inline arrays, e.g. `i32[5]`) carry a sema-stamped `BoundsCheckPolicy` on each `arr[i]`. When sema's bounds pass proves `0 ≤ idx < N` against the live range scope it stamps `Elided` and codegen emits the bare GEP. When the index is unprovable, the policy stays `Checked` and codegen emits a single unsigned compare `icmp uge idx, N` that traps through `axle_panic_oob(idx, N)` (`axle_common::abi::symbol::PANIC_OOB`) before the GEP. The guard is in `axle_codegen::hir_codegen::mem::index`.
- **Heap buffers** (`malloc<T>(N)`) and **dynamic `T[]`** carry a 16-byte `[ i64 capacity | i64 length ]` header (`axle_common::limits::ARRAY_HEADER_SIZE`) written by `malloc<T>(n)` codegen (`axle_codegen::hir_codegen::mem::malloc_array`); the pointer handed to user code points **past** it, so indexing and SIMD loads address element 0 directly and `free` recovers the libc base at `ptr + ARRAY_CAP_OFFSET`. A `Checked` index into a dynamic `T[]` now emits a runtime guard that loads the `length` at `ptr - 8` (stamped `!invariant.load`, so it hoists out of loops) and traps through `axle_panic_oob(idx, len)` on `idx ≥ len`. A const-count buffer (`malloc<T>(N)` with literal `N`, carried on `HirLocal::static_buf_count`) guards against the compile-time `N` instead — LLVM's SCEV can drop that one in a `for i { buf[i] }` loop. The guard is in `axle_codegen::hir_codegen::mem::index::gep`. SIMD `i8x16.load` is `Elided` (intentionally unchecked).

## Element cleanup walk

For element types that carry ownership (`HeapShared<U>` or a user class with a `drop()`), `hir_passes::drop_insertion` emits the cleanup as `HirStmtKind::FreeArray { ptr, element_cleanup }`, where `element_cleanup : ArrayElementCleanup` is `RefcountDec(class)`, `DtorThenFree(class)`, or `None`. The walk reads the element count from the `[ capacity | length ]` header (`length` at `ptr - 8`) and, after the per-slot work, frees the libc base at `ptr + ARRAY_CAP_OFFSET` (the header start, not the user pointer). For the two non-`None` shapes codegen lowers a slot-iteration walk before the buffer `free` :

```llvm
for i in 0..len(arr) {
    let elem = arr[i]
    if elem != null {
        ; RefcountDec(class) — axle_refcount_decrement(elem); on the
        ;   strong-count == 1 branch: <class>::__dtor(elem) if registered,
        ;   then axle_shared_free(elem)
        ; DtorThenFree(class) — <class>::__dtor(elem) if registered, then
        ;   libc::free(elem)
    }
}
libc::free(arr)
```

`axle_shared_free` only releases the block — it never invokes a user destructor — so the `RefcountDec` walk calls U's dtor itself on the last-strong drop, mirroring the single-object `alloc::refcount::emit_dec_with_drop` path. The element-cleanup shape is decided by `Walker::classify_array_element` (in `hir_passes::drop_insertion`) : `HeapShared<U>` → `RefcountDec(class)` ; a class with a registered destructor → `DtorThenFree(class)` ; everything else → `None`.

## Refcount on element assignment

`arr[i] = x` for an element type that carries a refcount header runs both sides of the rebind through `hir_passes::refcount_balance` : `RefcountDec(load(target))` fires on the slot's prior value before the store, and `RefcountInc(rhs)` fires on the new value after. Codegen materialises both in `assignment/assign.rs::lower_assign`.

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
On an assignment whose target is an owned-array local and whose RHS peels
to another owned-array local (`drop_realiased_array_cleanup`), it
*deregisters* the target's scope-exit free. The source remains the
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
body frees each owned field — a `HirStmtKind::FreeArray { ptr:
this.field, element_cleanup }` per `T[]` field (reusing the same
element classification as the local-cleanup walk), a `RefcountDec` per
`Shared<U>` field. The receiver crosses the ABI as a pointer
(`HeapOwned<User(class)>`), like every method, so the StackDtor /
refcount-drop call sites can pass the object pointer. A class with an
explicit destructor is left untouched (the registry allows one dtor
per class; the explicit body owns its cleanup). The pass runs after
the naming table is frozen — the appended function takes a fresh
`FunctionId`, shifting no existing id. Single-object `HeapOwned<T>`
fields, multi-level inheritance, and **stdlib handle classes** (whose
`new` returns an opaque FFI handle, so the synthesised dtor is never
invoked from user code) are out of scope here — see
`.claude/roadmap/remaining.md`.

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
