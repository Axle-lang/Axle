//! Rust FFI implementations for the Axle standard library.
//!
//! Each module group below is the Rust half of a stdlib module
//! group whose signatures live in `crates/5-stdlib/axle_stdlib/axle/<group>/`.
//! `#[axle_native]` attributes on the public fns are what bind the
//! Rust side to the Axle side.
//!
//! ## Group layout
//!
//! - `io`          — empty; `std/io` is pure Axle over `std/ffi/libc/fs`
//!   plus the `axle_libc_stdin` runtime shim (see `native/io/mod.rs`)
//! - `core`        — `util` / `checks` / `bits` / `ascii`
//! - `text`        — `text`, `encoding`, `escape`, `csv`, `json`,
//!   `url`, `uuid`, `hashing`, `version`, `checksum`
//! - `net`         — `net`, `dns`, async HTTP
//! - `sys`         — `sys`, `process`; `env` / `cli` / `sysinfo` are pure
//!   Axle over the runtime's `axle_rt_*` shims and have no Rust half
//! - `system`      — `log`
//! - `time`        — `time`, `datetime`
//! - `numeric`     — `math`, `random`
//! - `concurrent`  — `concurrent`
//!
//! The `collections` group (`ArrayList<T>` / `HashSet<T>` /
//! `HashMap<K, V>`) is pure Axle — monomorphised into stdlib bitcode,
//! so it carries no Rust FFI surface.
//!
//! Internal infrastructure (`errors`, `handles`) lives at this
//! level rather than inside a group — every group depends on it.
//! The FFI marshalling primitives (`AxleString`, `AxleException`,
//! `raise`) live in `axle_runtime::marshal` and are imported
//! directly by each module that needs them.

pub mod diagnostics;
pub mod errors;
pub mod handles;

pub mod concurrent;
pub mod core;
pub mod io;
pub mod net;
pub mod numeric;
pub mod sys;
pub mod system;
pub mod text;
pub mod time;
