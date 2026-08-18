# Element copy-ownership contract

A spread/concat copies element *slots*. What that means depends on the element
type; the disposition is decided by sema and stamped as `copy_inc`.

## Copy-ownership rules

| Element type `T` | Copy semantics | `copy_inc` | Result-array teardown (by `drop_insertion`) |
|---|---|---|---|
| scalar (`i8..i64`, `f32/f64`, `bool`, `char`) | byte copy | `None` | bare `libc::free(buf)` |
| `Task<T>` / `Future<T>` handle | byte copy (a handle is a plain `i64` in the shared handle space) | `None` | bare `libc::free(buf)` |
| `string` (plain / borrowed) | pointer copy, **borrowed** | `None` | bare `free(buf)`, strings untouched (no double-free — matches the borrowed-`string[]` rule) |
| `Shared<U>` (`HeapShared<User>`) | pointer copy + **`RefcountInc` per copied slot** (co-own) | `Some(class_of U)` | `FreeArray { RefcountDec(class) }` — one dec per slot, balancing the incs |
| trait object (`dyn Trait`) | pointer copy; box conservatively leaked (as in `HeapArrayInit`) | `None` | bare `free(buf)` |
| **owned non-shared** class (has a `drop()` / owns a heap field) | — | — | **rejected: E0737** |

## The `Shared<U>` case — the load-bearing one

Copying `arr1`'s N `Shared` handles into the result bumps each referent's strong
count by 1 (co-ownership), and the result array's synthesised
`FreeArray { RefcountDec }` at scope exit decrements each once. Combined with
`arr1`'s own scope-exit per-element dec, the count returns to zero exactly once.
This is the identical model already used for `arr[i] = shared` co-ownership
([`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md)
§"Refcount on element assignment"); we reuse `ArrayElementCleanup::classify`
and the per-slot `RefcountInc` emitter rather than inventing a new path.

## The **owned non-shared** element — rejection

The owned non-shared element is rejected because a copy would produce two
owners of the same object pointer → double `__dtor` + double `free` at
teardown. `E0604` already gates such elements out of generic collections; the
same reasoning applies here. Hint: wrap elements in `Shared<U>`.

---

## See also

- [lowering.md](lowering.md) — drop insertion, element cleanup
- [semantics.md](semantics.md) — evaluation order, interaction with other language features
- [`../../../memory/tiers/dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md) — element co-ownership model
- [../array-spread-concat.md](../array-spread-concat.md) — parent index
