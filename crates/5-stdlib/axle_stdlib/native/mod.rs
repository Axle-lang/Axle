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
//! `core` and `collections` are pure Axle and have no directory.
//!
//! - `text`        — `text`, `json`, `regex`, `uuid`
//! - `net`         — sockets, DNS, the socket waits
//! - `io`          — the reads and writes of a pipe or a terminal
//! - `sys`         — `sys`, `process`
//! - `system`      — `log`
//! - `numeric`     — `math`, `random`
//! - `concurrent`  — locks, channels, atomics, latches
//!
//! Internal infrastructure (`errors`, `handles`, `caller_buffer`) lives at this
//! level rather than inside a group — every group depends on it.
//! The FFI marshalling primitives (`AxleString`, `AxleException`,
//! `raise`) live in `axle_runtime::marshal` and are imported
//! directly by each module that needs them.

pub(crate) mod caller_buffer;
pub(crate) mod class_names;
pub mod diagnostics;
pub mod errors;
pub mod handles;

pub mod concurrent;
pub mod io;
pub mod net;
pub mod numeric;
pub mod sys;
pub mod system;
pub mod text;
