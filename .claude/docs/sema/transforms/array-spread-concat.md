# Array spread & concatenation — `ArrayConcat`

A spread inside an array literal (`[a, ...arr, b]`), the `+` operator on two
arrays, and the `.concat()` method all lower to one HIR node — `ArrayConcat` —
which builds a fresh runtime-sized heap `T[]` by copying each segment in order.

The node exists because a spread's length is known only at run time: a literal
containing a spread, and every concat, produces `Array { size: Dynamic }`
carrying the standard `[ capacity | length ]` header, never a fixed `T[N]`.

```axle
let head : i32[] = [0];
let tail : i32[] = malloc<i32>(2);  tail[0] = 5; tail[1] = 6;
let all  : i32[] = [ ...head, 99, ...tail ];   // {0, 99, 5, 6}, length 4
let cat  : i32[] = head + tail;                // {0, 5, 6}
let cat2 : i32[] = head.concat(tail);          // identical lowering
```

`a + b` and `a.concat(b)` are exactly `[ ...a, ...b ]` — one lowering, one set
of ownership rules.

## The three surfaces

| Surface | Lowered at |
|---|---|
| `[a, ...arr, b]` | `hir_builder/expr/mem/collections.rs` — `array_init_with_target` |
| `a + b` | `hir_builder/expr/binary/dispatch.rs` — `route_add`'s array branch |
| `a.concat(b)` | the array-method dispatch, beside `arr.length` → `ArrayLen` |

All three call the shared `build_array_concat`
(`hir_builder/expr/mem/array_concat.rs`), which runs the three checks and
builds the `ArrayConcat` node. `...` outside a literal is rejected by
`convert_expression` reaching an unconsumed `ExpressionKind::Spread` (E0735)
— only the three lowerers above consume one before descending.

The literal path takes a second route when **no** element is a spread: a
fixed-arity literal stays `ArrayInit` (static) or `HeapArrayInit` (dynamic),
or becomes a named buffer when the target is dynamic, an element is heapable
and some element's subtree can unwind. That mechanism is
[`array-spread-concat/lowering.md`](array-spread-concat/lowering.md); the
element-ownership contract is
[`array-spread-concat/ownership.md`](array-spread-concat/ownership.md); the
language surface is [`array-spread-concat/semantics.md`](array-spread-concat/semantics.md).

## Evaluation order

Elements and spread sources are evaluated left to right, exactly once; for a
spread source the backing pointer and its length are each read once. The
result length is `Σ(1 per plain element) + Σ(length of each spread source)`,
computed at run time. A spread **copies** its source's slots — the source is
borrowed, untouched, still owned by whoever owned it.

## Element copy-ownership

What "copy a slot" means is decided by sema and stamped as `copy_inc`:

| Element type `T` | Copy | `copy_inc` | Result teardown |
|---|---|---|---|
| scalar (`i8..i64`, `f32`/`f64`, `bool`, `char`) | byte copy | `None` | bare `free(buf)` |
| `Future<T>` handle | byte copy (a plain handle value) | `None` | bare `free(buf)` |
| `string` (plain / borrowed) | pointer copy, borrowed | `None` | bare `free(buf)`, payloads untouched |
| `Shared<U>` | pointer copy **+ `RefcountInc` per slot** | `Some(class of U)` | `FreeArray { RefcountDec(class) }` |
| trait object (`dyn Trait`) | pointer copy; box conservatively leaked | `None` | bare `free(buf)` |
| owned non-shared class | — | — | **rejected: E0737** |

The `Shared<U>` row is the load-bearing one: copying N handles bumps each
referent once, and the result array's synthesised per-element `RefcountDec`
at scope exit decrements each once, so the count returns to zero exactly once.
The model is the one already used for `arr[i] = shared` element assignment
([`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)),
reusing `ArrayElementCleanup::classify` and the per-slot `RefcountInc` emitter
rather than a new path.

The owned non-shared row is rejected because a copy would produce two owners
of one object pointer — double `__dtor` and double `free`. The fix at the use
site is to wrap them in `Shared<U>`. A fresh rvalue spread over a `Shared`
element is first lifted into a `let` temp, so the copy is balanced by that
temp's own release; the details are in [ownership.md](array-spread-concat/ownership.md).

## The node

```rust
// axle_hir::expr — a `ArrayConcat` segment.
pub enum HirArraySegment {
    One(HirExpr),      // one element, typed as the array element type
    Spread(HirExpr),   // a `T[]` source (Static or Dynamic), copied elementwise
}

// HirExprKind:
ArrayConcat {
    segments: Vec<HirArraySegment>,
    /// Alloc tier, finalised by `hir_analyses::alloc_routing::decide_array_concat`.
    strategy: HirAllocStrategy,
    /// `Some(class)` when the element type is `Shared<U>`: codegen emits one
    /// `RefcountInc(class)` per copied slot, balanced by the result array's
    /// per-element `RefcountDec` at teardown. `None` for scalar / borrowed
    /// `string` / trait-object elements.
    copy_inc: Option<TypeId>,
    /// Atomic vs. plain shape of the per-slot increment, stamped by
    /// `hir_analyses::thread_locality`, so the co-owning inc and the
    /// balancing dec always agree.
    atomicity: RefcountAtomicity,
},
```

`HirExpr.ty` is `Array { elem, size: Dynamic }`, so the element type is
recovered through `ty.array_element()` exactly as for `HeapArrayInit`.

## Stamps

| Field | Writer | Reader |
|---|---|---|
| `copy_inc` | `hir_builder` (at construction) | `aggregates::array_concat` |
| `strategy` | `alloc_routing::strategy::decide_array_concat` | `mem::malloc_array_core` call site |
| `atomicity` | `hir_analyses::thread_locality` (same fact as `RefcountInc`'s) | the per-slot inc |

The tier `decide_array_concat` stamps is the header-bearing heap path; the
libc-vs-huge choice is a runtime decision inside `malloc_array_core`, on the
same runtime-count path `malloc<T>(n)` takes — a total size that depends on a
spread is not a compile-time constant.

## Teardown

`drop_insertion` treats `ArrayConcat` as an owned-dynamic-array producer, the
class `HeapArrayInit` and `MallocArray` already belong to: the local's release
is filed against the backing and runs once at scope exit as
`FreeArray { element_cleanup }` / `DropArray`, with
`ArrayElementCleanup::classify` run on the element type. The alias and
reassignment guards (`OriginMap`, `drop_realiased_array_cleanup`) apply
unchanged — a concat result is a fresh buffer, so it is always a new origin.

## Codegen

`aggregates::array_concat(cg, segments, strategy, copy_inc, atomicity, array_ty)`
(`aggregates/array/concat.rs`), routed from `expr/dispatcher.rs`. Every read is of
a stamped field:

1. Pre-evaluate operands once, left to right — each `One` to an SSA value,
   each `Spread` to its user pointer plus its length (a header load, or the
   const `N` for a static source).
2. `total = Σ1 + Σlen`, then one `mem::malloc_array_core` call.
3. Walk the segments in order, copying each slot and emitting
   `RefcountInc(class)` when `copy_inc` is `Some`.
4. Return the user pointer past the header.

The copy loop and header GEP mirror `heap_init.rs`; the per-slot inc reuses
the existing `refcount::refcount_inc` emitter, keyed on `copy_inc` and never
on the element type. No new `__axle_*` symbol: allocation, `ARRAY_HEADER_SIZE`
and the tier-agnostic free are the ones `malloc<T>(n)` already uses.

## Interactions

- **Ownership keywords**: the result is an owned heap `T[]`; sources are read
  as borrowed, and the copy severs any aliasing, so no `E0513` escape is
  introduced.
- **Exceptions / async**: `ArrayConcat` is neither a suspension point nor an
  arena allocation, so it is allowed in an `async fn` body: `async_check` lists
  it in the enumerated no-gate arm of its body walker. Its buffer is a frame
  local like any other.
- **Empty result**: `[]` with no declared element type stays the empty
  `ArrayInit`; into a declared `T[]` slot it is a zero-length `HeapArrayInit`.
  `[...empty]` yields a zero-length heap `T[]`.

## Diagnostics

| Code | Rejected |
|---|---|
| E0735 | `...` outside an array literal / `+` / `.concat` |
| E0736 | a spread, `+` or `.concat` operand that is not `T[]` |
| E0737 | a copy of an element type that owns a resource |
| E0001 | element heterogeneity, reused from the literal path |

`Vec<...>` (SIMD), `Range<T>` and tuples are not array element types, so a
spread of one is an E0736. In-place mutation helpers (`push`, `append`) are
deliberately absent — `+` is the building operation.

## See also

- [`array-spread-concat/lowering.md`](array-spread-concat/lowering.md) — the
  fixed-arity and named-buffer paths, and how a spread is detected
- [`array-spread-concat/ownership.md`](array-spread-concat/ownership.md) —
  the copy-ownership contract in full
- [`array-spread-concat/semantics.md`](array-spread-concat/semantics.md) —
  grammar, evaluation, and the rest of the language's interactions
- [`../../concurrency/join-all.md`](../../concurrency/join-all.md) — the
  `Future<T>[]` buffer `await all` materialises through `ArrayConcat`
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)
  — the dynamic-array header, free path and element-cleanup matrix reused here
- [`../analyses/lowering-stamps.md`](../analyses/lowering-stamps.md) — the
  stamped-field discipline `copy_inc` / `strategy` follow
