//! Rust FFI implementations for the Axle standard library.
//!
//! Each module group below is the Rust half of a stdlib module
//! group whose signatures live in `crates/5-stdlib/axle_stdlib/axle/<group>/`.
//! `#[axle_native]` attributes on the public fns are what bind the
//! Rust side to the Axle side.
//!
//! ## Group layout
//!
//! A group is here only when some module of it needs a Rust native — a
//! syscall, an OS handle, a C library, an intrinsic with no Axle spelling.
//! `core`, `io` and `collections` are pure Axle and have no directory.
//!
//! - `text`        — `text`, `json`, `regex`, `uuid`
//! - `net`         — sockets, DNS, the async socket futures
//! - `sys`         — `sys`, `process`
//! - `system`      — `log`
//! - `numeric`     — `math`, `random`
//! - `concurrent`  — locks, channels, atomics, latches
//!
//! Internal infrastructure (`errors`, `handles`) lives at this
//! level rather than inside a group — every group depends on it.
//! The FFI marshalling primitives (`AxleString`, `AxleException`,
//! `raise`) live in `axle_runtime::marshal` and are imported
//! directly by each module that needs them.

pub(crate) mod class_names;
pub mod diagnostics;
pub mod errors;
pub mod handles;

pub mod concurrent;
pub mod net;
pub mod numeric;
pub mod sys;
pub mod system;
pub mod text;
