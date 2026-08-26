//! `std/sys` group — runtime primitives (clock, OS info, exit/sleep),
//! process state and lifecycle, OS-standard directory lookups, argv
//! parsing, and host introspection.

pub mod cli;
pub mod env;
pub mod process;
pub mod sys;
pub mod sysinfo;
