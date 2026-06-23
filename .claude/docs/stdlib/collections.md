# `std/collections`

Generic collections monomorphised per `(class, mono-dim)` tuple. Sema instantiates `ArrayList<i32>` etc. into a fresh `HirTypeDef::Class`, cached on `LowerCtx::generic_instances` keyed by `(template_id, mono_dims)`.

Mono dims: `i32` / `i64` / `f64` / `string`.

**Dimension erasure.** A type-arg's mono dimension is its ABI width, not its source type (`mono_dimension_in`). Every class type-arg — a stdlib handle class (`i64` raw pointer) *or* an 8-byte heap pointer (`File`, `Socket`, a user class) — collapses to the **`i64`** dimension. The cache key keys on the dimension, so `ArrayList<File>` and `ArrayList<Socket>` share **one** instance (the `_i64` shim, identical GEP layout / sizeof). The instance freezes its `type_args` from the first site, so if `ArrayList<File>` is instantiated first, `socketList.get(0)` is *statically typed* as `File`. This is sound at the binary level (both are `i64`) — the cost is a source-level type-surface limitation, never a miscompile. A non-class wrapper around a primitive (`ArrayList<shared i32>`) has no flat ABI and is rejected.

Backing — all three classes are **pure Axle**, monomorphised into stdlib bitcode (no native shim):
- `ArrayList<T>` — a growing array (`data : T[]` over `libc_malloc`, ×2 growth) in `axle/collections/arraylist.axle`.
- `HashSet<T>` — an open-addressing SwissTable (the `HashMap` table without the value array) in `axle/collections/hashset.axle`.
- `HashMap<K, V>` — an open-addressing SwissTable in `axle/collections/hashmap.axle`.

`axle/collections/collections.axle` is the umbrella file: it carries only the framework interfaces. The implementations sit one-per-file beside it. Class resolution is by bare name, so `use std::collections::ArrayList;` (and `HashSet` / `HashMap`) resolves regardless of which file holds the class.

## `class ArrayList<T>`

T ∈ {i32, i64, f64, string}.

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

K ∈ {i32, i64, string} — **f64 keys deliberately unsupported** (NaN inequality + float-precision-as-equality footguns).
V ∈ {i32, i64, f64, string}. 12 K/V pairs total.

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

## Reserved interfaces

Also defined for forward-compat in `axle/collections/collections.axle`: `interface Iterator<T>`, `interface Collection<T>`, `interface List<T>`, `interface Map<K, V>`, `interface Set<T>` — documentation today, functional once interface dispatch lands.
