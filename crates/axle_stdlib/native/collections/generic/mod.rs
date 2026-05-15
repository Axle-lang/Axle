//! Generic-collections Rust FFI surface.
//!
//! One `#[axle_native]` per `(class, T-or-K×V, method)` triple. Sema
//! mangles call sites through `mangle_generic_method` so the user
//! never sees the explicit symbol — `new ArrayList<i32>().add(42)`
//! routes to `__axle_stdlib_collections_ArrayList_i32_add` here.
//!
//! Storage shape:
//!   - `ArrayList<T>`  → `Mutex<Vec<S>>` (one type per T)
//!   - `HashSet<T>`    → `Mutex<HashSet<S>>` for hashable T; f64
//!     falls back to `Mutex<Vec<S>>` (linear scan) so the FFI
//!     surface stays uniform across the four mono dimensions.
//!   - `HashMap<K, V>` → `Mutex<HashMap<KS, VS>>`. K ∈ {i32, i64,
//!     string}; f64 keys are intentionally not provided
//!     (NaN-equality + precision footguns).
//!
//! Split into per-collection submodules (audit V2 phase 2):
//! * [`arraylist`] — ArrayList<T> × {i32, i64, f64, string}
//! * [`hashset`]   — HashSet<T> × {i32, i64, string} + f64 fallback
//! * [`hashmap`]   — HashMap<K, V> × 3 K dims × 4 V dims = 12

mod arraylist;
mod hashmap;
mod hashset;
