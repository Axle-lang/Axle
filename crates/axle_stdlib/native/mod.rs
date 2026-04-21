//! Rust FFI implementations for the Axle standard library.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §4.2 / §4.5. Each module here
//! is the Rust half of a stdlib module whose signatures live in
//! `crates/axle_stdlib/axle/*.axle`. `#[axle_native]` attributes
//! on the public fns are what binds the Rust side to the Axle
//! side (§5.3); until S.3 annotates every impl, some exports
//! remain private helpers — those get upgraded one module at a
//! time.

pub mod collections;
pub mod concurrent;
pub mod errors;
pub mod handles;
pub mod io;
pub mod marshal;
pub mod net;
pub mod system;
