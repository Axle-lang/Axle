//! `std/util` — `Pair<A, B>` and `Optional<T>` are pure-Axle.
//!
//! No FFI is needed today: every method is implementable directly
//! in `axle/util.axle`. This file is kept as a placeholder so the
//! `axle/<module> ↔ native/<module>` pairing convention stays
//! 1-for-1. It grows when (a) lambda support lands and we ship
//! `Optional.map` etc. that needs Rust-side trampolining, or
//! (b) `Result<T, E>` gains FFI helpers.
