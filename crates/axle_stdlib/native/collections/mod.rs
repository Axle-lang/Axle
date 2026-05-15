//! `std/collections` group — generic monomorphised collections.
//!
//! Per-T `#[axle_native]` symbols live in [`generic`]; sema clones
//! `ArrayList<T>` / `HashSet<T>` / `HashMap<K, V>` methods at every
//! call site and the linker pairs them with the symbols below.
pub mod generic;
