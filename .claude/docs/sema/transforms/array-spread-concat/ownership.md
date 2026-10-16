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
| `string` (plain / borrowed) | pointer copy, **borrowed** | `None` | bare `free(buf)`; the strings are not freed, so there is no double free |
| `Shared<U>` (`HeapShared<User>`) | pointer copy and **`RefcountInc` per copied slot** (co-own) | `Some(class_of U)` | `FreeArray { RefcountDec(class) }`: one decrement per slot, balancing the increments |
| trait object (`dyn Trait`) | pointer copy | `None` | bare `free(buf)` |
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
count by 1 (co-ownership). The result array's synthesised `FreeArray { RefcountDec }`
at scope exit decrements each slot once. Together with `arr1`'s own scope-exit
per-element decrement, the count returns to zero exactly once. This is the same
model that `arr[i] = shared` uses for element co-ownership
([`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md#refcount-on-element-assignment)).
The copy reuses `ArrayElementCleanup::classify` and the per-slot refcount
emitter, so there is no separate path.

## Fresh operands are given a name

A copy of a `Shared` slot co-owns it. An operand that is a fresh rvalue, such as
`new shared Node(…)` or a call result, has no binding that would release that
co-ownership, and its count would never return to zero. Sema therefore lifts
each such operand into a synthesised `let` temp before the node is built:

- a spread source that is a fresh rvalue
  (`materialise_fresh_owned_operands` → `spread_source_is_fresh_rvalue`);
- when the element type co-owns, a plain element that is a `SharedAlloc` or a
  `Call` (`plain_element_is_fresh_owned`).

The temp's own scope-exit release then balances the copy. A place read (a
local, a parameter, a field or an index) is an existing owner, so it is left
alone: the copy is balanced by that owner's release.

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
