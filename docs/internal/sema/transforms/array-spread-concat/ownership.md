# Element copy-ownership contract

A spread or concatenation copies element **slots**: each slot's value is written
into the new buffer. Whether that copy is a plain byte move or a second owner
depends on the element type. Sema decides which, and stamps the answer as
`copy_inc` on the `ArrayConcat` node. Codegen only reads the stamp.

```text
source buffer   [ A | B ]        A and B are Shared<Node> handles
                   │   │
copy into result   ▼   ▼          copy_inc = Some(Node):
result buffer   [ A | B | A | B ]  each copied slot does RefcountInc(Node)
```

## Copy-ownership rules

| Element type `T` | Copy semantics | `copy_inc` | Result-array teardown (by `drop_insertion`) |
|---|---|---|---|
| scalar (`i8..i64`, `f32/f64`, `bool`, `char`) | byte copy | `None` | bare `libc::free(buf)` |
| `Future<T>` handle | byte copy (a handle is a plain `i64` in the shared handle space) | `None` | bare `libc::free(buf)` |
| `string` (plain / borrowed) | pointer copy, **borrowed** | `None` | bare `drop buf`; the strings are not freed, so there is no double free |
| `Shared<U>` (`HeapShared<User>`) | pointer copy and **`RefcountInc` per copied slot** (co-own) | `Some(class_of U)` | `FreeArray { RefcountDec(class) }`: one decrement per slot, balancing the increments |
| trait object (`Trait`) | pointer copy | `None` | bare `drop buf` |
| **owned non-shared** class (has a `drop()` / owns a heap field) | none: the copy is refused | none | **rejected: E0737** |

A `Future<T>` handle is classified as a scalar by `is_scalar_elem`
(`hir_builder/expr/mem/collections.rs`), so it takes the `None` row. A trait
object's box is conservatively leaked and does not free per slot, which is the
rule `is_heapable_elem` documents in the same file.

The rule that matters is the `Shared<U>` row. `classify_copy_inc` returns
`Some(class)` by calling `peel_class_id` on the element type, and returns an
error for any element that is not one of the accepted shapes. The rejection is
therefore a single decision point, not a list of special cases.

## The `Shared<U>` case — the load-bearing one

Copying `arr1`'s N `Shared` handles into the result bumps each referent's strong
count by 1 (co-ownership). The result array's `FreeArray { RefcountDec }` at
scope exit decrements each slot once, and `arr1`'s own release does the same, so
the count returns to zero exactly once.

This is the model `arr[i] = shared` uses for element co-ownership
([`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md#refcount-on-element-assignment)).
The copy reuses `ArrayElementCleanup::classify` and the per-slot refcount
emitter, so there is no separate path.

## Fresh operands are given a name

A copy of a `Shared` slot co-owns it. An operand that is a fresh rvalue, such as
`share new Node(…)` or a call result, has no binding that would release that
co-ownership, and its count would never return to zero. Sema therefore lifts
each such operand into a synthesised `let` temp before the node is built:

- a spread source that is a fresh dynamic array: a call, a nested concat, or
  the value block that wraps a concat with fresh sources
  (`spread_source_is_fresh_rvalue`, `is_wrapped_fresh_concat`);
- when the element type co-owns, a plain element that is a `SharedAlloc` or a
  `Call` (`plain_element_is_fresh_owned`).

`materialise_fresh_owned_operands` does the lifting, and `wrap_concat_in_scope`
encloses the temps and the node in one value block. The temp's own scope-exit
release balances the copy.

A place read (a local, a parameter, a field or an index) is an existing owner,
so it is left alone, and so is a ternary or a `match`, which may yield one.

Guard: `tests/samples/compile_pass/arrays/concat_chained_rvalue.axle`,
`concat_fresh_plain_shared_element_freed.axle`, `spread_rvalue_shared.axle`.

## A string outlives the function that put it in

The new array holds the pointer of each `string`, and nobody releases a text through
it. So the text must not be freed by the function that made it:

```text
let last = made(n);            last ──► "made 1"
return [...names, last];       result [ … | ● ]──► "made 1"
└─ the exit leaves `last`      freeing it here would hand out a slot over freed bytes
```

Two walks ask it, each its own question:

| Question | Answered by |
|---|---|
| Does this function still free `last`? | `HirExpr::kept_operands`, read by [`ffi-string-ownership.md`](../../analyses/effects/ffi-string-ownership.md) |
| Does the callee keep the `last` it was lent? | `store_away`, see [`call-retention.md`](../../../memory/ownership/call-retention.md) |

Guard: `tests/samples/compile_pass/memory/a_string_put_in_a_joined_array_outlives_the_function.axle`.

## The **owned non-shared** element — rejection

An owned non-shared element is rejected because a copy would give two owners
the same object pointer. Teardown would then run `__dtor` twice and call `free`
twice. The diagnostic's hint is to wrap the elements in `Shared<…>`.

The same reasoning is behind **E0604**, which refuses owned elements in generic
collections (`error/msg/oop.rs`).

## See also

- [`lowering.md`](lowering.md) — drop insertion, element cleanup
- [`semantics.md`](semantics.md) — evaluation order, interaction with other language features
- [`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md) — element co-ownership model
- [`../array-spread-concat.md`](../array-spread-concat.md) — parent index
