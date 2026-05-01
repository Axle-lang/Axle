//! Rust FFI implementations for the Axle standard library.
//!
//! Each module here is the Rust half of a stdlib module whose
//! signatures live in `crates/axle_stdlib/axle/*.axle`.
//! `#[axle_native]` attributes on the public fns are what bind
//! the Rust side to the Axle side.

pub mod collections;
pub mod concurrent;
pub mod errors;
pub mod handles;
pub mod io;
pub mod marshal;
pub mod net;
pub mod process;
pub mod system;
