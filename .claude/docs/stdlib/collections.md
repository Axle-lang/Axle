# `std/collections`

Generic collections are **fully monomorphised** — sema instantiates
`ArrayList<i32>` etc. into a fresh `HirTypeDef::Class`, cached on
`GenericsCtx::instances` keyed by the **concrete type-argument tuple**.
`ArrayList<File>` and `ArrayList<Socket>` are **distinct instances**, each
carrying its real `type_args`; nothing collapses to an ABI dimension, and the
return type is never frozen across uses — each concrete instance keeps its
own `type_args` rather than sharing one erased `_i64` shape.

These three classes are **pure Axle** (no native shim). They are
instantiated **in the user's compilation, from method bodies carried in the
stdlib metadata** — see
[`../sema/lowering/stdlib-generic-monomorphisation.md`](../sema/lowering/stdlib-generic-monomorphisation.md).
There are **no hand-written per-`(K, V)` factory shims** and **no
fixed type matrix**: any type argument works (primitives, strings, user
classes, nested generics), bounded only by what `hash_key` accepts for a
*key* and by the owned-element rules below.

- `ArrayList<T>` — a growing array (`data : T[]` over `libc_malloc`, ×2
  growth) in `axle/collections/arraylist.axle`.
- `HashSet<T>` — an open-addressing SwissTable (the `HashMap` table without
  the value array) in `axle/collections/hashset.axle`.
- `HashMap<K, V>` — an open-addressing SwissTable in
  `axle/collections/hashmap.axle`.

`axle/collections/collections.axle` is the umbrella file: it carries only the
framework contracts. The implementations sit one-per-file beside it. Class
resolution is by bare name, so `use std::collections::ArrayList;` (and
`HashSet` / `HashMap`) resolves regardless of which file holds the class.

**Key types.** A `HashMap` key / `HashSet` element must be a type `hash_key`
can hash (i32 / i64 / string / a class by pointer identity); `f64` keys are
rejected (NaN-inequality + float-precision-as-equality footguns) — collect
floats in an `ArrayList<f64>`.

**Keying.** `hash_key` mixes a 128-bit key drawn once per process from the OS
CSPRNG, so a container's bucket layout differs on every run (HashDoS-safe).
The containers' own `hash_key` calls arrive by template instantiation and
never cross the AST lowerer, so the flag that gates the key's draw is
derived by a whole-program scan of the final HIR
(`hir_analyses::hash_key_usage`, [`../sema/analyses/shape.md`](../sema/analyses/shape.md)) —
not at the lowering site, which cannot see them.

**Owned-element teardown.** Element ownership is re-derived per
monomorphised instance (the carried bodies store an abstract `TypeParam`
element; `hir_builder::stdlib_class::instantiate` re-classifies once the
element type is concrete):

- **`Shared<U>` elements compile** — co-owned. Every public-mutator element
  store gets a balancing `RefcountInc`
  (`instantiate::element_ownership::insert_element_incs`), the synthesised
  destructor decs each live slot, and an overwrite of a still-live slot
  (`put` over an existing key, an insert into a `remove` tombstone) is
  reclaimed by a `HirStmtKind::ReclaimSlot` before the store. The caller
  keeps its reference — a `Shared<U>` element is never consumed.
- **`string` elements are owned by the instance, and acquired by copy** — the
  backing `T[] → string[]` fields are stamped
  (`HirProgram::owned_string_array_fields`) so the synthesised destructor frees
  each live slot via `axle_string_free`. What the instance frees is a payload of
  its own: a `string` carries no refcount to share, so the copy is what the
  container gets. The store itself is a plain move and the element parameter is
  stamped `ContainerMove::Consumes`; the copy is inserted **at the call site** by
  `hir_passes::container_acquire`, which wraps the argument whenever its source
  survives the call and hands a dying producer's buffer over untouched. So
  `m.put(s, v); s.length` is a correct program (the consumed argument is the
  copy), and `m.put(i.toString(), v)` allocates once rather than twice — as
  does `let k = i.toString(); m.put(k, v);`, where the name is read only by
  the call and so dies at it.
  Deciding at the call site means the cost follows the *call*, not the store: an
  overwrite of an existing key still copies, because the caller cannot know the
  key is already there.
- **By-value owned / heap class elements are rejected** at the
  instantiation site with **E0604** (a class declaring a destructor or
  owning a heap field has no per-element store-inc, so the instance would
  leak it). Use a value / primitive element or wrap the class in
  `Shared<T>`.
- **A scalar key/value pair is one array, not two.** The sources declare
  `keys : K[]` beside `values : V[]`, which is what a `string` key wants: its slot
  is an 8-byte pointer, so the key array stays dense. For a scalar pair there is
  nothing to halve, and `instantiate::fuse_entries` lays the instantiation out as
  one array of `{k, v}` — one buffer allocated and freed per map instead of two.
  Measured: a workload that churns maps gains 1.14× to 1.39×, while a single
  long-lived map gains ~nothing, which is what says the allocation rather than the
  cache line is what it buys.

See [`../memory/runtime/destructors.md`](../memory/runtime/destructors.md)
§"Generic stdlib collections" for the full teardown mechanics and
[`../errors/catalogue.md`](../errors/catalogue.md) for E0604 / E0501.

## `class ArrayList<T>`

`T` is any monomorphisable element type (primitives, strings, classes).

| Method | Signature | Throws |
|---|---|---|
| `add(value)` | `(T) : bool` — always `true` (matches `List`/`Collection`) | — |
| `get(index)` | `(i32) : T \| null` — `null` when out of range | — |
| `set(index, value)` | `(i32, T) : bool` — `false`, and nothing written, when out of range | — |
| `replace(index, value)` | `(i32, T) : T` — the displaced value | `IndexOutOfBoundsException` |
| `removeAt(index)` | `(i32) : T` | `IndexOutOfBoundsException` |
| `pop()` | `() : T \| null` — the last element, removed; `null` when empty | — |
| `indexOf(value)` / `contains(value)` | `(T) : i32` / `(T) : bool` | — |
| `sort` | `() : void` (ascending) · `(dir : Sort) : void` | — |
| `sortDescending` | `() : void` (descending) | — |
| `reserve(capacity)` | `(i64) : void` | — |
| `size` / `isEmpty` | `() : i32` / `() : bool` | — |
| `clear` | `() : void` | — |

### Sort algorithm selection

`sort` and `sortDescending` use `match type T` to choose the optimal algorithm:

- **Integer / `bool` / `char` / `f32` / `f64`**: in-place **LSD radix sort** keyed by the
  `sortKey(x) : i64` builtin (order-preserving bit map; `getUnchecked` /
  `setUnchecked` ping-pong scatter, per-byte `OR^AND` skip). Descending uses
  an inverted key (no reverse pass). The scatter moves elements between two
  buffers through the intrinsics, and is sound because `sort()`'s
  `match type` routes only a scalar `T` to it: every element move is a
  refcount-neutral copy.
  `ArrayList.get` / `set` reach their slot through the same node a checked
  `arr[i]` lowers to, so the per-instance ownership bookkeeping
  (`element_ownership`, `element_reclaim`) applies to them unchanged.
- **`string` / class**: comparison **introsort** over `compare(a, b)`
  (median-of-3 quicksort + heapsort depth-fallback + insertion-sort base
  case, O(n log n) worst case). Owned-string safe: swaps source from Index
  reads / locals, never an element `Param` store.

### Buffer allocation

`reserve(capacity)` pre-grows the backing buffer to `capacity` slots up front
(like `Vec::with_capacity`); never shrinks.

## `class HashSet<T>`

T ∈ {i32, i64, string} — **f64 elements deliberately unsupported**, the same rule (and reason) as `HashMap` keys: `hash_key` rejects floats (NaN inequality + float-precision-as-equality footguns). Collect floats in an `ArrayList<f64>` instead.

| Method | Signature |
|---|---|
| `add(value)` / `remove(value)` | `(T) : bool` |
| `contains(value)` | `(T) : bool` |
| `size` / `isEmpty` | `() : i32` / `() : bool` |
| `clear` | `() : void` |

## `class HashMap<K, V>`

A key `K` must be a type `hash_key` can hash (i32 / i64 / string / a class
by pointer identity) — **f64 keys deliberately unsupported** (NaN inequality
+ float-precision-as-equality footguns; collect floats in an `ArrayList<f64>`).
The value `V` is any monomorphisable type. There is **no fixed K/V matrix**:
each `new HashMap<K, V>()` site monomorphises the class on demand from the
body carried in the stdlib metadata, so there are no hand-written per-`(K, V)`
factory shims.

| Method | Signature | Throws |
|---|---|---|
| `put(key, value)` | `(K, V) : void` | — |
| `get(key)` | `(K) : V \| null` — `null` on a miss | — |
| `getOrDefault(key, defaultValue)` | `(K, V) : V` — returns `defaultValue` on miss | — |
| `remove(key)` | `(K) : bool` — true iff key was present | — |
| `containsKey(key)` | `(K) : bool` | — |
| `size` / `isEmpty` | `() : i32` / `() : bool` | — |
| `clear` | `() : void` | — |

`get` returns `V | null` — `null` on a miss, never a throw. `get(k) ?? d`
and `getOrDefault(k, d)` are equivalent single-probe miss-with-defaults;
`get(k) != v` compares directly (a `null` miss is never equal to `v`). A
value-primitive `V` keeps its full range under `V | null` (a present flag
rides alongside the payload, so a stored `0` is distinct from absence).

### The slot token — spending one probe instead of two

`HashMap` exposes four internal slot-addressing methods, each carrying an
`@upsert("…")` role, so `hir_passes::upsert_idiom` can fuse the counting idiom
(`let c = m.getOrDefault(k, 0); m.put(k, c + 1);`) into a single probe:

| Method | Role | Contract |
|---|---|---|
| `__locate(key)` | `probe` | the one probe; returns a slot token, negative on a miss |
| `__valueAtOr(slot, defaultValue)` | `slot_read` | reads the slot directly, no probe |
| `__setValueAt(slot, value)` | `slot_write` | overwrites an **occupied** slot; never inserts, so it runs no load-factor check and cannot rehash |
| `put` / `getOrDefault` | `insert` / `lookup` | the un-fused pair the rewrite starts from |

The token is a raw index, valid only until the table rehashes. What keeps it
valid across the fused sequence is a **proof**, not the role's word:
[`hir_passes::upsert_idiom::slot_preserving`](../sema/analyses/slot-preserving.md) reads the
bodies of `__valueAtOr` and `__setValueAt` and admits the container only if
neither can move the geometry — no whole-field store, no allocation, no teardown,
and nothing called that fails the same test. `__setValueAt` is one element write,
so it passes; a version of it that bumped a counter field would not, and the
fusion would decline rather than write through a stale index.

What the role still asserts on the author's word is *semantic*: that
`__setValueAt` writes an occupied slot. Writing into an empty one would corrupt
the size count, and nothing catches that — the proof is about slot validity, not
about the container's bookkeeping.

`__valueAt(slot)` is the no-default sibling, used where a miss is already
excluded.

The rewrite matches these **roles**, never these names: a container that
declares the same five parts earns the same fusion, and dropping the annotations
here costs a probe and changes nothing else. Mechanics:
[`../sema/pipeline/overview.md`](../sema/pipeline/overview.md) §`upsert_idiom`.

## Reserved traits

Also defined in `axle/collections/collections.axle`: `trait Iterator<T>`,
`trait Collection<T>`, `trait List<T>`, `trait Map<K, V>`, `trait Set<T>` —
named contracts a class opts into with `: Trait`, where the conformance check
enforces the required method set.
