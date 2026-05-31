//! `std/util` — `Pair<A, B>` and `Optional<T>` are pure-Axle.
//!
//! No FFI is needed: every method is implementable directly in
//! `axle/util.axle`. This file is kept as a placeholder so the
//! `axle/<module> ↔ native/<module>` pairing convention stays
//! 1-for-1. It carries FFI helpers only for methods that need
//! Rust-side trampolining (e.g. `Optional.map` under lambda support)
//! or `Result<T, E>` FFI.
