//! `std/sys` group — runtime primitives (clock, OS info, exit/sleep) and
//! process state and lifecycle.
//!
//! The rest of the group has no Rust half: `std/sys/env`, `std/sys/cli` and
//! `std/sys/sysinfo` are pure Axle over the runtime's `axle_rt_*` shims, and
//! carry no native file at all.
//!
//! `std/sys/process` is two files rather than one, split by subject:
//! [`process`] is what this process knows about *itself* (argv, cwd,
//! environment, identity), [`subprocess`] the `ProcessBuilder` / `Process`
//! pair that starts and drives another one. Both export the same
//! `__axle_stdlib_process_*` namespace, which is what pairs them with the one
//! `axle/sys/process.axle`.

pub mod process;
pub mod subprocess;
pub mod sys;
