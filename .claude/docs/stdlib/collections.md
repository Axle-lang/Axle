# `std/collections`

Generic collections are **fully monomorphised** — sema instantiates
`ArrayList<i32>` etc. into a fresh `HirTypeDef::Class`, cached on
`LowerCtx::generic_instances` keyed by the **concrete type-argument tuple**.
`ArrayList<File>` and `ArrayList<Socket>` are **distinct instances**, each
carrying its real `type_args`; nothing collapses to an ABI dimension and the
return type is never frozen across uses (the old "dimension erasure" model,
with its `(template_id, mono_dims)` key and shared `_i64` instance, is gone).

These three classes are **pure Axle** (no native shim). They are
instantiated **in the user's compilation, from method bodies carried in the
stdlib metadata** — see
[`../sema/lowering/stdlib-generic-monomorphisation.md`](../sema/lowering/stdlib-generic-monomorphisation.md).
There are **no hand-written per-`(K, V)` factory shims** any more, and **no
fixed type matrix**: any type argument works (primitives, strings, user
classes, nested generics), bounded only by what `hash_key` accepts for a
*key* and by the owned-element limitation below.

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

**Owned-element limitation.** A collection of elements that need per-element
teardown — a `Shared<U>` element or an `own` class element — does not yet
compile: the element-store `add(value)` stores a borrow into a backing-array
slot that outlives the call, so it escapes its owner (E0513). (Writing the
nested type now *parses* — `ArrayList<Shared<Point>>` — since the parser
splits the fused `>>` close; the rejection is the store-escape, not the type
syntax or its ABI, which `mono_dimension_in` already flattens to `i64`.) Until
the fix lands, the carried bodies freeze per-element cleanup as `None`, so the
leak it would cause is unreachable. The design that lifts the blocker
(refcounted `Shared<U>` elements first — re-classify the slot cleanup to
`RefcountDec` and balance an inc-on-store / dec-on-drop per instance — then
`own` move-elements) is in
[`.claude/plans/owned-collections.md`](../../plans/owned-collections.md); see
also [`../memory/runtime/destructors.md`](../memory/runtime/destructors.md)
and `.claude/roadmap/remaining.md`.

## `class ArrayList<T>`

`T` is any monomorphisable element type (primitives, strings, classes).

| Method | Signature | Throws |
|---|---|---|
| `add(value)` | `(T) : bool` — always `true` (matches `List`/`Collection`) | — |
| `get(index)` | `(i32) : T \| null` — `null` when out of range | — |
| `set(index, value)` | `(i32, T) : T` | `IndexOutOfBoundsException` |
| `removeAt(index)` | `(i32) : T` | `IndexOutOfBoundsException` |
| `indexOf(value)` / `contains(value)` | `(T) : i32` / `(T) : bool` | — |
| `size` / `isEmpty` | `() : i32` / `() : bool` | — |
| `clear` | `() : void` | — |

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

## Reserved traits

Also defined in `axle/collections/collections.axle`: `trait Iterator<T>`,
`trait Collection<T>`, `trait List<T>`, `trait Map<K, V>`, `trait Set<T>` —
named contracts a class opts into with `: Trait`, where the conformance check
enforces the required method set.
