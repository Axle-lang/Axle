# `std/collections`

**What it is.** The generic collection classes `ArrayList`, `HashMap` and `HashSet`. **Why it matters.** Each concrete instance is generated for the types it holds, so no element type is erased. **How to use it.** Write the element type in the declaration, and read the element-ownership rules below before storing owned values.

```axle
use std::collections::ArrayList;
use std::collections::HashMap;

fn demo() : void {
    var xs : ArrayList<i32> = new ArrayList<i32>();
    xs.add(3);
    xs.add(1);
    let first : i32 = xs.get(0) ?? -1;      // checked read, never throws

    var counts : HashMap<string, i32> = new HashMap<string, i32>();
    let seen : i32 = counts.getOrDefault("a", 0);
    counts.put("a", seen + 1);
}
```

## How the generics are instantiated

Generic collections are **fully monomorphised**. Sema instantiates `ArrayList<i32>` and the other
concrete forms into a fresh `HirTypeDef::Class`, cached on `GenericsCtx::instances` keyed by the
**concrete type-argument tuple**.

`ArrayList<File>` and `ArrayList<Socket>` are therefore **distinct instances**, each carrying its
own `type_args`. Nothing collapses to an erased ABI shape, and no return type is frozen across uses.

The three classes are **pure Axle**: no native shim. They are instantiated **in the user's compilation** from method bodies carried in the stdlib metadata. See
[`../sema/lowering/stdlib-generic-monomorphisation.md`](../sema/lowering/stdlib-generic-monomorphisation.md).

There are **no hand-written per-`(K, V)` factory shims** and **no fixed type matrix**.

Any type argument works (primitives, strings, user classes, nested generics), bounded only by what `hash_key` accepts for a *key* and by the owned-element rules below.

| Class | File | Backing store |
|---|---|---|
| `ArrayList<T>` | `axle/collections/arraylist.axle` | `data : T[]` from `new T[n]`, doubled on growth |
| `HashSet<T>` | `axle/collections/hashset.axle` | open-addressing SwissTable, no value array |
| `HashMap<K, V>` | `axle/collections/hashmap.axle` | open-addressing SwissTable, parallel `keys` and `values` |

`axle/collections/collections.axle` is the umbrella file. It carries only the framework contracts (the reserved traits, see below).

The implementations sit one per file beside it. Class resolution is by bare name, so `use std::collections::ArrayList;` (and `HashSet` / `HashMap`) resolves whichever file holds the class.

**Where growth lives.** `__grow` picks the step and `HashMap.__rehashInto` moves the entries; both are declared `@heat(cold)`: `branch_outline` splits a region only when it allocates *directly*, and `put` reaches the allocation through a call, so it would not fire. Declared cold, the helper answers `Never` to the inline decision and every inlined `put` keeps the capacity test and a call.

`ArrayList.__growTo` is deliberately *not* cold. A helper that takes `self` by address pins a stack-promoted list in memory, since an `alloca` whose address reaches a call cannot be split into registers, so every `add` would reload `cap` and store `len`. Folded in, the list stays in registers and the growth is one `realloc` on the rare path. Guard: `collection_growth_ir` in `axle_cli`'s integration tests.

**Key types.** A `HashMap` key or `HashSet` element must be a type `hash_key` can hash: `i32`, `i64`, `string`, an `enum` (hashed by its tag, as `==` compares it), or a user class, which hashes by **pointer identity**. `f64` is rejected, because NaN inequality and float precision make equality unreliable. Collect floats in an `ArrayList<f64>` instead.

**Keying.** `hash_key` mixes a 128-bit key. The key is a process-random value written into `@axle_hash_seed_lo` / `_hi` by `main`'s prologue, so a container's bucket layout differs from run to run (HashDoS-safe).

The prologue draws it only when a `hash_key` call survives in the final HIR: `hir_analyses::hash_key_usage` stamps `HirProgram::uses_hash_key` by a whole-program scan, see [`../sema/analyses/shape.md`](../sema/analyses/shape.md). The containers' own `hash_key` calls arrive through template instantiation, after the AST lowerer, so no lowering site could see them.

### Owned-element teardown

Element ownership is re-derived for each monomorphised instance. The carried bodies store an abstract `TypeParam` element, and `hir_builder::stdlib_class::instantiate` re-classifies once the element type is concrete.

- **`Shared<U>` elements compile**, co-owned. Every public-mutator element store gets a balancing `RefcountInc` (`instantiate::element_ownership::insert_element_incs`). The synthesised destructor decrements each live slot.

  An overwrite of a still-live slot (a `put` over an existing key, or an insert into a `remove` tombstone) is reclaimed by a `HirStmtKind::ReclaimSlot` before the store. The caller keeps its own reference: a `Shared<U>` element is never consumed.
- **`string` elements are owned by the instance and acquired by copy.** The backing `T[] → string[]` fields are stamped in `HirProgram::owned_string_array_fields`, so the synthesised destructor frees each live slot with `axle_string_free`. The store is a plain move, and the element parameter is stamped `ContainerMove::Consumes`.

  The copy is inserted **at the call site** by `hir_passes::string_acquire`, which wraps the argument whenever its source survives the call, and hands a dying producer's buffer over untouched.

  So `m.put(s, v); s.length` is a correct program, because the consumed argument is the copy. `m.put(i.toString(), v)` allocates once, not twice. Deciding at the call site means the cost follows the *call*, not the store: an overwrite of an existing key still copies, because the caller cannot know the key is already there.
- **By-value owned or heap-class elements are rejected** at the instantiation site with **E0604**, wherever the declaration sits (one written below its use is judged once the crate's declarations are lowered).

  So is a `struct` that holds an array, an object or a `Shared<T>`: the collection runs no teardown over its fields, and a reader would hand back a second value naming what the slot still holds. A class that declares a destructor, or owns a heap field, has no per-element store increment, so the instance would leak it. Use a value or primitive element, or wrap the class in `Shared<T>`.
- **A scalar key/value pair is one array, not two.** The sources declare `keys : K[]` beside `values : V[]`, which suits a `string` key: its slot is an 8-byte pointer, so the key array stays dense.

  For a scalar pair, `instantiate::fuse_entries` lays the instantiation out as one array of `{k, v}`. Each map then allocates and frees one buffer instead of two. The gain is largest for maps built and dropped in a loop. A single long-lived map allocates once either way, so it gains little.

See [`../memory/runtime/destructors.md`](../memory/runtime/destructors.md) (the "Generic stdlib collections" section) for the full teardown mechanics, and [`../errors/catalogue.md`](../errors/catalogue.md) for E0604 and E0501.

## `class ArrayList<T>`

A growing array. `T` is any monomorphisable element type (primitives, strings, classes).

The class holds three fields, `data`, `len` and `cap`. It starts with an eight-slot buffer, and the buffer doubles whenever an `add` finds it full.

The file also declares `enum Sort { Up, Down }`, the direction argument of `sort(dir)`.

| Method | Signature | Throws |
|---|---|---|
| `add(value)` | `(T) : bool`, always `true` (matches `List` / `Collection`) | — |
| `get(index)` | `(i64) : T \| null`, `null` when out of range | — |
| `getOrDefault(index, defaultValue)` | `(i64, T) : T`, `defaultValue` when out of range | — |
| `getUnchecked(index)` | `(i64) : T`, unguarded: the caller guarantees `0 <= index < size` | — |
| `set(index, value)` | `(i64, T) : bool`, `false` and nothing written when out of range | — |
| `setUnchecked(index, value)` | `(i64, T) : void`, unguarded: the caller guarantees the range | — |
| `replace(index, value)` | `(i64, T) : T`, returns the displaced value | `IndexOutOfBoundsException` |
| `removeAt(index)` | `(i64) : T`, shifts later elements down | `IndexOutOfBoundsException` |
| `pop()` | `() : T \| null`, removes and returns the last; `null` when empty | — |
| `indexOf(value)` | `(T) : i64`, `-1` when absent | — |
| `contains(value)` | `(T) : bool` | — |
| `sort()` | `() : void`, ascending | — |
| `sort(dir)` | `(Sort) : void`, `Sort::Up` or `Sort::Down` | — |
| `sortDescending()` | `() : void` | — |
| `reserve(capacity)` | `(i64) : void`, grows once, never shrinks | — |
| `size()` / `isEmpty()` | `() : i64` / `() : bool` | — |
| `clear()` | `() : void`, keeps the buffer | — |
| `nextSlot(start)` / `elementAt(slot)` | `(i64) : i64` / `(i64) : T`, the pair `for (x of list)` walks by | — |
| `elementAtChecked(slot)` | `(i64) : T`, refuses a slot outside `[0, size)` | `IndexOutOfBoundsException` |

`get` and `pop` return a nullable, so the idiomatic checked reads are `xs.get(i) ?? fallback` and `xs.pop()` in a `match`. `removeAt` is the one that throws.

`size()` returns an `i64`, the exact element count the internal length holds. The `Collection` / `List` / `Set` / `Map` contracts declare the same width.

### Sort algorithm selection

`sort` and `sortDescending` use `match type T` to choose the algorithm, so each `T` gets exactly one body:

- **`i8`, `i16`, `i32`, `i64`, `bool`, `char`, `f32`, `f64`**: an in-place **LSD radix sort** keyed by the `sortKey(x) : i64` builtin, an order-preserving bit map.

  The sort counts one byte at a time between two buffers and skips every byte that never varies across the keys. Descending runs the same sort on the inverted key, so no reverse pass is needed. Every element move is a refcount-neutral copy, because `sort`'s `match type` routes only a scalar `T` here.
- **Every other element type** (`string`, classes, unsigned integers): a comparison **introsort** over `compare(a, b)`.

  It is a median-of-3 quicksort that falls back to heapsort past a depth budget of `2 * floor(log2 n)`, with insertion sort on small ranges. The worst case stays `O(n log n)`.

  Descending runs the ascending introsort and then reverses the range in place. Swaps read through `Index` loads and locals, so an owned `string` moves between slots and is never released in the middle of a sort.

### Buffer allocation

`reserve(capacity)` grows the backing buffer to `capacity` slots once. A bulk load that knows its final size pays one allocation, and the adds that follow never reallocate. `reserve` never shrinks the buffer.

## `class HashSet<T>`

A membership set: an unordered collection of distinct elements, built on the same SwissTable as `HashMap`, without the value array. `add` either inserts the element or reports that it was already present. Elements must be hashable by `hash_key`, the same rule as `HashMap` keys: `f64` is rejected.

| Method | Signature |
|---|---|
| `add(value)` | `(T) : bool`, `true` only on a genuine insert |
| `remove(value)` | `(T) : bool`, `true` when the element was present |
| `contains(value)` | `(T) : bool` |
| `size()` / `isEmpty()` | `() : i64` / `() : bool` |
| `clear()` | `() : void`, keeps the capacity |
| `nextSlot(start)` / `elementAt(slot)` | `(i64) : i64` / `(i64) : T`, the pair `for (x of set)` walks by; the order is the table's, not insertion order |
| `elementAtChecked(slot)` | `(i64) : T ! IndexOutOfBoundsException`, refuses an out-of-range or unoccupied slot |

## `class HashMap<K, V>`

A key `K` must be a type `hash_key` can hash: `i32`, `i64`, `string`, an `enum` (by its tag), or a user class (by pointer identity). **`f64` keys are rejected** for the NaN and precision reasons above. The value `V` is any monomorphisable type. There is no fixed K/V matrix: each `new HashMap<K, V>()` site instantiates the class on demand from the carried body.

| Method | Signature | Throws |
|---|---|---|
| `put(key, value)` | `(K, V) : void`, overwrites an existing binding | — |
| `get(key)` | `(K) : V \| null`, `null` on a miss | — |
| `getOrDefault(key, defaultValue)` | `(K, V) : V`, `defaultValue` on a miss | — |
| `remove(key)` | `(K) : bool`, `true` iff the key was present | — |
| `containsKey(key)` | `(K) : bool` | — |
| `size()` / `isEmpty()` | `() : i64` / `() : bool` | — |
| `clear()` | `() : void` | — |
| `nextSlot(start)` / `elementAt(slot)` | `(i64) : i64` / `(i64) : K`, the pair `for (key of map)` walks by; the key is read, the value with `get(key)` | — |
| `elementAtChecked(slot)` | `(i64) : K`, refuses an out-of-range or unoccupied slot | `IndexOutOfBoundsException` |

`get` returns `V | null`, and a miss is `null`, never a throw. `get(k) ?? d` and `getOrDefault(k, d)` are equivalent single-probe miss-with-default forms. A value-primitive `V` keeps its full range under `V | null`, because a present flag rides alongside the payload: a stored `0` is distinct from absence.

### Layout

The table is three parallel arrays.

The `meta` array holds one control byte per slot, plus a 16-byte mirror at the end so a SIMD group load that wraps past the last slot still reads valid bytes.

```text
meta  : i8[cap + 16]   one control byte per slot, then 16 mirror bytes
keys  : K[cap]         key of each slot
values: V[cap]         value of each slot

control byte
  0x00..0x7F  occupied, low 7 bits = h2 (hash tag)
  0x80        empty          ends a probe chain
  0xFE        tombstone      removed, probes walk over it
```

A lookup hashes the key once. The hash picks a starting slot, and the probe reads the 16 control bytes of the group from there.

The low 7 bits of the hash (`h2`) are compared against all 16 control bytes in one SIMD operation. Only the lanes that match are checked with `==` on the real key. The probe stops at the first group holding an empty byte.

Growth runs when `(len + tombstones) * 8 >= cap * 7`, a 7/8 load factor. The capacity grows by **4** while it is below 65 536 slots and by **2** above that: quadrupling spares a short-lived table most of its rehashes, doubling keeps a large one from holding slots it never fills. The test runs once the probe has found the key absent, so an overwrite never rehashes; after a growth, the new key takes the first empty slot of its chain in the new table.

When live entries fill at most half the table, the rehash keeps the capacity and only evicts tombstones. Otherwise a steady put/remove stream would grow the table without bound.

### The slot token: spending one probe instead of two

`HashMap` exposes internal slot-addressing methods, so the counting idiom `let c = m.getOrDefault(k, 0); m.put(k, c + 1);` can run on a single probe. `hir_passes::upsert_idiom` recognises the pair and rewrites it onto these methods:

| Method | Role | Contract |
|---|---|---|
| `__locate(key)` | `probe` (`@upsert("probe")`) | the one probe; returns a slot index, `-1` on a miss |
| `__valueAtOr(slot, defaultValue)` | `slot_read` (`@upsert("slot_read")`) | reads the slot, or `defaultValue` when `slot` is `-1`; no probe |
| `__setValueAt(slot, value)` | `slot_write` (`@upsert("slot_write")`) | overwrites an **occupied** slot; never inserts, so it runs no load-factor check and cannot rehash |
| `__valueAt(slot)` | none | the no-default read, used where a miss is already excluded |
| `put` / `getOrDefault` | `insert` / `lookup` | the un-fused pair the rewrite starts from |

The slot index is valid only until the table rehashes. The fused sequence stays valid because of a
**proof**, not because of the role's word.

[`hir_passes::upsert_idiom::slot_preserving`](../sema/analyses/slot-preserving.md) reads the bodies
of `__valueAtOr` and `__setValueAt` and admits the container only if neither can move the geometry:
no whole-field store, no allocation, no teardown, and nothing called that fails the same test.

`__setValueAt` writes one element, so it passes. A version that bumped a counter field would not
pass, and the fusion would decline rather than write through a stale index.

What the role still asserts on the author's word is **semantic**: `__setValueAt` writes an occupied slot. Writing into an empty one would corrupt the size count, and nothing catches that. The proof concerns slot validity, not the container's bookkeeping.

The rewrite matches these **roles**, never these names. A container that declares the same parts earns the same fusion. The mechanics are in [`../sema/pipeline/overview.md`](../sema/pipeline/overview.md).

## Iteration: `for (x of c)`

`ArrayList<T>`, `HashSet<T>` and `HashMap<K, V>` (over its keys) are walked by `for (x of c)`. The loop is not a language feature of those classes: it is the `Iterable<T>` protocol, two methods every one of them declares.

| Method | Meaning |
|---|---|
| `nextSlot(start : i64) : i64` | the first live slot at or after `start`, or a negative number when none remains |
| `elementAt(slot : i64) : T` | the element held in a slot `nextSlot` returned |

A slot is a position in the collection's own storage: an index for the list, a table position for the hash containers (empty and removed slots are skipped).

- The loop owns the cursor and re-searches before every read, so it never reads a position the collection has since invalidated.
- Sema writes the loop as the `while` an author would write over those two calls ([`../sema/checks/range-and-double-await.md`](../sema/checks/range-and-double-await.md)).
- The loop binding is a **borrow of the slot's element**, as `get(i)`'s result is.

`elementAt` carries no `!` clause, because the desugared loop is ordinary code and a raising read would force the exception into every enclosing `for` body. Its argument is what `nextSlot` answered.

A program holding a slot from any other source calls **`elementAtChecked(slot)`**, which validates the position — the list's element count, or the hash containers' control byte — and raises `IndexOutOfBoundsException`.

`elementAt` on an out-of-contract slot aborts the process with a message (the list checks the slot against its length, a hash container against its control byte) rather than reading an unwritten slot or a released key. It still cannot raise, which is why the checked read exists.

### The binding after a mutation

- The loop is memory-safe when its body adds or removes elements: every step re-searches.
- Which elements it visits afterwards is unspecified.
- Removing or overwriting the element the binding names releases its storage, so the binding is dead after any call that may write the container (`remove`, `set`, `clear`, …): reading it is E0501, as a binding handed to an `own` parameter is. Only a container held in a plain local or parameter is tracked; one reached through a field is left to the runtime.
- `tests/samples/compile_pass/loops/for_of_mutates_collection.axle` holds the discipline the rule asks for (take what you need from the element, then mutate); `compile_fail/ownership/container_removed_while_iterated.axle` holds the refused read.

### Why two calls and not an iterator object

- An iterator object is one allocation per loop, and one more class to keep in step with its collection's storage.
- The cursor in the loop is the part that object would have held: a counter the loop owns, searched and read through two calls on the collection itself.
- The slot protocol allocates nothing per loop, and a user class that speaks `hasNext` / `next` still iterates through the iterator protocol.

### No `: Iterable<T>` clause on the collections

- The loop recognises the methods and their shapes.
- A clause would give every list a runtime type tag and dispatch rows nothing reads.
- A user class may list `: Iterable<T>` (or `: Iterator<T>`) to have its methods checked against the contract.

## Reserved traits

`axle/collections/collections.axle` declares `trait Iterator<T>`, `trait Iterable<T>`,
`trait Collection<T>`, `trait List<T>`, `trait Map<K, V>` and `trait Set<T>`.

`Iterator` and `Iterable` are the two protocols above, and a user class that lists either is held to
the contract, with `T` bound to the argument the clause wrote (`class C : Iterator<i32>` makes
`next` return `i32`).

`Collection`, `List`, `Map` and `Set` are named contracts a class opts into with `: Trait`; no class
in the stdlib opts into any of them.

> **Unverified:** that the conformance check enforces `Collection`, `List`, `Map` and `Set`'s required method sets against an opting class is not confirmed by a sample or test.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Reserved traits `Collection`, `List`, `Map`, `Set` | Declared, no stdlib class declares `: Trait` | The three concrete classes, each with an opt-in clause in its declaration |
| `Iterator` / `Iterable` clause on the stdlib collections | Not written: the loop reads the methods, and a clause would add an RTTI header and dispatch rows to every list | The three concrete classes, once a clause costs nothing |
| `for (x of map)` over entries | Walks the keys; read the value with `get(key)` | A tuple-returning `elementAt` on `HashMap` |
| An iterator object returned by a collection (`list.iterator()`) | Not available: a generic stdlib class cannot return another generic class built from its own parameter | Generic-in-generic instantiation in `stdlib_class::instantiate` |
| Reading the loop binding after the body removed or overwrote its element | Not refused: the binding names released storage (a use after free for `string` and `Shared<T>` elements) | A copy of the element at `elementAt`, or a use-after-mutation check on the binding |
| Adding or removing elements inside a loop over the same collection | Memory-safe (every step re-searches); which elements the loop visits is unspecified | — |
| `Map<K, V>.get` declares `throws NoSuchElementException`, while `HashMap.get` returns `V \| null` | The trait and the class answer a miss differently, so a `HashMap` cannot conform as written | `axle/collections/collections.axle` and `axle/collections/hashmap.axle` |
| By-value owned or heap-class elements | Rejected with E0604 (`This collection cannot hold a …`) | Per-element store increment and cleanup in `instantiate/element_ownership` and `instantiate/bounds.rs` (`element_needs_cleanup`) |
