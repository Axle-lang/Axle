# Dynamic arrays — `malloc<T>(n)` / `Free(arr)`

`malloc<T>(count : i64) : T[]` allocates a libc-backed contiguous
buffer of `count` `T` slots. It is the building block under every
pure-Axle collection (SwissTable `HashMap`, `ArrayList`, …) — fully
manual, fully predictable, no auto-promotion.

The liberation path is direct `libc::free()`. There is no per-element
walk: whether `free(arr)` is safe depends entirely on `T`.

## Surface syntax

```axle
let buf : i64[]    = malloc<i64>(16)      // contiguous 16 × i64 slot
let ks  : string[] = malloc<string>(64)   // 64 × i64 string handle
buf[0] = 42
buf[1] = buf[0] * 2
free(buf)                                 // explicit, or auto at scope exit
```

`free(arr)` is also inserted automatically by
[`transforms::drop_insertion`](../../../crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs)
at scope exit for any local typed `HirType::Array { size: Dynamic, .. }`.
Static-size arrays (`i32[5]`) skip the auto-free — they live on the
stack and double-freeing a stack address corrupts the allocator.

## Element-type safety matrix

| `T` in `malloc<T>(n)`                | `arr[i] = x` | `free(arr)` | Notes |
|--------------------------------------|--------------|-------------|-------|
| `i8` / `i16` / `i32` / `i64` / `boolean` / `char` | safe | safe | POD bytes, no inner ownership |
| `f32` / `f64`                        | safe | safe | POD bytes |
| `string`                             | safe | safe | `string` is an `i64` handle to an immutable global string — no refcount, no per-slot cleanup needed |
| `Shared<MyClass>` (`HeapShared<T>`)  | leaks (no `RefcountInc`) | leaks per non-null slot (no walk before `free`) | Rejected by sema with `E0512`. See §"Safety gate". |
| `User<MyClass>` (`new`-allocated, not `shared`) | leaks per slot | leaks per slot (no walk → no dtor) | Rejected by sema with `E0512`. |
| Pointer / `ptr<T>` / opaque handles  | safe | safe | The array owns the handle bytes, not what they point at |

`string` sits in the safe column because of how Axle represents the
type. A `string` value at the LLVM ABI is an `i64` handle into a
process-static table of immutable byte buffers — there is no per-
value refcount header. Storing the same string handle in two
`string[]` slots and freeing both arrays does **not** double-free
anything; the underlying bytes outlive the process. This is the
property that lets the SwissTable `HashMap<i64, string>` /
`HashMap<string, i64>` rehash by re-`free`-ing the old buffers.

## The `free()` is shallow — what that means

`free(buf)` lowers to one libc `free(ptr)` call
([`alloc/free.rs`](../../../crates/axle_codegen/src/hir_codegen/alloc/free.rs)).
The codegen does not look at `T` ; the runtime does not look at the
slot bytes. Concretely, calling `malloc<Shared<Buf>>(8)` then
populating each slot and freeing the array leaves every `Buf`
allocation orphaned : nothing decrements their refcounts, so they
never reach 0, so the dtor + `axle_shared_free` path never runs and
the payloads plus their 16 B refcount headers leak for the lifetime
of the process. The same applies to a user class allocated through
`new MyClass(...)` and stored in a `User<MyClass>[]` slot.

## Refcounted element walk — the gap

To make `Shared<T>[]` / `User<T>[]` safe,
`transforms::drop_insertion::mk_dec_stmt` would emit a slot-iteration
loop **before** `Free(arr)` when the element type carries an
ownership header :

```text
for i in 0..len(arr) {
    if arr[i] != null { RefcountDec(arr[i]) }
}
free(arr)
```

This path is not wired.
[`drop_insertion.rs:49-57`](../../../crates/axle_sema/src/hir_builder/transforms/drop_insertion.rs#L49-L57)
classifies element types only as `Dynamic` vs `Static` — it never
peels into the `elem`. The matching codegen entry would extend
[`alloc/free.rs`](../../../crates/axle_codegen/src/hir_codegen/alloc/free.rs)
to take an element-type discriminator. Sema rejects
`malloc<Shared<T>>(n)` with `E0512` (§"Safety gate" below) so the
leak cannot ship without the walker.

## Refcount on element assignment — second gap

Independently of the walker, `arr[i] = x` does not run refcount ops :
the store goes through
[`assignment/assign.rs::lower_assign`](../../../crates/axle_codegen/src/hir_codegen/assignment/assign.rs)
which copies the handle bytes via `typed_store(ptr, value, T)`
without an `axle_refcount_increment` on the new value or an
`axle_refcount_decrement` on the slot's prior value. Rebinding a
slot of a `Shared<T>[]` leaks the old value AND under-counts the new
one ; a later walker-before-free would then dec the count below 0
and abort. Both hooks (walker, store-side inc/dec) must land
together before refcounted element types pass sema.

## Aliasing — `let a = b` on a dynamic array

`drop_insertion` tracks per-binding ownership, not per-allocation
origin. So :

```axle
let buf : i64[] = malloc<i64>(16)
let alias : i64[] = buf
// Both `buf` and `alias` get a `Free(...)` emitted at scope exit.
// First free succeeds; second free is a use-after-free of a libc
// heap slot — UB or abort depending on allocator hardening.
```

The fix is either to reject `let a = b` on a dynamic-array local at
sema or to run an origin map (mirror of
[`transforms::escape::collector`](../../../crates/axle_sema/src/hir_builder/transforms/escape/collector.rs))
that collapses both bindings onto a single cleanup site.

## Safety gate — `E0512`

Sema emits `E0512 — refcounted element type in dynamic array` for any
`malloc<T>(n)` where `T` is `HeapShared<...>` or a user class with a
destructor. The gate keeps the leak from compiling until the
element-walk + per-slot refcount hooks land. The escape hatch is to
box the refcounted handle into a non-shared wrapper (e.g. an `i64`
handle table) — the same pattern the stdlib's pre-pure-Axle native
collections used.

## Why not `axle_arena_allocate` for the buffer?

Dynamic arrays from `malloc<T>(n)` are usually long-lived —
collection backing buffers that survive across many function calls.
The arena's per-function reset would free the buffer the moment the
constructor returns. `Shared<T[]>` (refcounted array wrapper) was an
earlier design — abandoned because it doubles the allocation count
(header for the array + header for each refcounted element) and the
dec-path becomes recursive. Plain `malloc<T>(n)` + explicit / auto
`free(arr)` is the simplest contract that maps cleanly to libc and
lets the collection author own the memory lifecycle explicitly.

## See also

- [`heap.md`](heap.md) — owned `new T(...)` allocations (single-object cousin)
- [`shared-refcount.md`](shared-refcount.md) — what `Shared<T>` is and the layout the missing walker would consume
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructor invocation contract (also missing for array-element walk)
