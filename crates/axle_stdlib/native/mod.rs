//! Rust FFI implementations for the Axle standard library.
//!
//! Each module group below is the Rust half of a stdlib module
//! group whose signatures live in `crates/axle_stdlib/axle/<group>/`.
//! `#[axle_native]` attributes on the public fns are what bind the
//! Rust side to the Axle side.
//!
//! ## Group layout
//!
//! The `io` group (`io`, `path`) is pure Axle over libc stdio and the
//! `axle_rt_*` runtime fs shims — no Rust FFI surface here.
//!
//! - `core`        — `util` / `checks` / `bits` / `ascii`
//! - `text`        — `text`, `encoding`, `escape`, `csv`, `json`,
//!   `url`, `uuid`, `hashing`, `version`, `checksum`
//! - `net`         — `net`, `dns`
//! - `system`      — `system`, `process`, `env`, `cli`, `sysinfo`, `log`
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

pub mod errors;
pub mod handles;

pub mod async_offload;
pub mod concurrent;
pub mod core;
pub mod net;
pub mod numeric;
pub mod system;
pub mod text;
pub mod time;
