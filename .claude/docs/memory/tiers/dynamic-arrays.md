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
[`hir_passes::drop_insertion`](../../../crates/axle_sema/src/hir_passes/drop_insertion)
at scope exit for any local typed `HirType::Array { size: Dynamic, .. }`.
Static-size arrays (`i32[5]`) skip the auto-free — they live on the
stack and double-freeing a stack address corrupts the allocator.

## Element-type safety matrix

| `T` in `malloc<T>(n)`                | `arr[i] = x` | `free(arr)` | Notes |
|--------------------------------------|--------------|-------------|-------|
| `i8` / `i16` / `i32` / `i64` / `boolean` / `char` | safe | safe | POD bytes, no inner ownership |
| `f32` / `f64`                        | safe | safe | POD bytes |
| `string`                             | safe | safe | `string` is an `i64` handle to an immutable global string — no refcount, no per-slot cleanup needed |
| `Shared<MyClass>` (`HeapShared<T>`)  | `RefcountInc(new)` / `RefcountDec(old)` on every store | walk increments-and-frees each non-null slot before `libc::free(arr)` | Lowered through `FreeArrayWithRefcountWalk` ; no leak |
| `User<MyClass>` (`new`-allocated, not `shared`) with `~MyClass()` | dtor on overwritten slot, copy of incoming handle | walk calls `<class>::__dtor(slot)` + `libc::free(slot)` per non-null slot before `libc::free(arr)` | Lowered through `FreeArrayWithDtorWalk(class)` ; no leak |
| Pointer / `ptr<T>` / opaque handles  | safe | safe | The array owns the handle bytes, not what they point at |

`string` sits in the safe column because of how Axle represents the
type. A `string` value at the LLVM ABI is an `i64` handle into a
process-static table of immutable byte buffers — there is no per-
value refcount header. Storing the same string handle in two
`string[]` slots and freeing both arrays does **not** double-free
anything; the underlying bytes outlive the process. This is the
property that lets the SwissTable `HashMap<i64, string>` /
`HashMap<string, i64>` rehash by re-`free`-ing the old buffers.

## Element cleanup walk

For element types that carry ownership (`HeapShared<U>` or a user class with `~U()`), `hir_passes::drop_insertion` emits a slot-iteration sub-block before `libc::free(arr)`. The HIR shape is `HirStmtKind::FreeArray { ptr, element_cleanup: Some(block) }` ; codegen lowers it to :

```llvm
for i in 0..len(arr) {
    let elem = arr[i]
    if elem != null {
        ; element_cleanup block — RefcountDec(elem) or <class>::__dtor(elem) + libc::free(elem)
    }
}
libc::free(arr)
```

The element-cleanup shape is decided by `hir_passes::drop_insertion::classify::classify_cleanup` exhaustively on `elem.peel_class_id()` + presence of a destructor / refcount header.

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
