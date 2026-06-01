# `std/collections`

Generic collections monomorphised per `(class, mono-dim)` tuple. Sema instantiates `ArrayList<i32>` etc. into a fresh `HirTypeDef::Class`.

Mono dims: `i32` / `i64` / `f64` / `string`.

Backing:
- `ArrayList<T>` / `HashSet<T>` are native-Rust-backed: the modules under `native/collections/generic/` (`arraylist.rs`, `hashset.rs`) ship one `#[axle_native]` per `(class, T, method)` triple via `paste!`-generated wrappers, storing `parking_lot::Mutex<Vec<…>>` / `Mutex<HashSet<…>>` through the handle registry.
- `HashMap<K, V>` is **pure Axle** — an open-addressing SwissTable implemented in `axle/collections/collections.axle` (no native shim).

## `class ArrayList<T>`

T ∈ {i32, i64, f64, string}.

| Method | Signature | Throws |
|---|---|---|
| `add(value)` | `(T) : void` | — |
| `get(index)` | `(i32) : T` | `IndexOutOfBoundsException` |
| `set(index, value)` | `(i32, T) : T` | `IndexOutOfBoundsException` |
| `removeAt(index)` | `(i32) : T` | `IndexOutOfBoundsException` |
| `indexOf(value)` / `contains(value)` | `(T) : i32` / `(T) : boolean` | — |
| `size` / `isEmpty` | `() : i32` / `() : boolean` | — |
| `clear` | `() : void` | — |

## `class HashSet<T>`

T ∈ {i32, i64, f64, string}. `f64` is backed by a `Vec` linear scan (no `Hash` impl on Rust's `f64`); the others use `HashSet`.

| Method | Signature |
|---|---|
| `add(value)` / `remove(value)` | `(T) : boolean` |
| `contains(value)` | `(T) : boolean` |
| `size` / `isEmpty` | `() : i32` / `() : boolean` |
| `clear` | `() : void` |

## `class HashMap<K, V>`

K ∈ {i32, i64, string} — **f64 keys deliberately unsupported** (NaN inequality + float-precision-as-equality footguns).
V ∈ {i32, i64, f64, string}. 12 K/V pairs total.

| Method | Signature | Throws |
|---|---|---|
| `put(key, value)` | `(K, V) : void` | — |
| `get(key)` | `(K) : V` | `NoSuchElementException` |
| `getOrDefault(key, defaultValue)` | `(K, V) : V` — returns `defaultValue` on miss | — |
| `remove(key)` | `(K) : boolean` — true iff key was present | — |
| `containsKey(key)` | `(K) : boolean` | — |
| `size` / `isEmpty` | `() : i32` / `() : boolean` | — |
| `clear` | `() : void` | — |

Use `getOrDefault` for hot-path lookups : it does one SwissTable probe
per call whereas the `containsKey + get` guard pattern does two.

## Reserved interfaces

Also defined for forward-compat: `interface Iterator<T>`, `interface Collection<T>`, `interface List<T>`, `interface Map<K, V>`, `interface Set<T>` — documentation today, functional once interface dispatch lands.
