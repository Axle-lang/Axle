//! The names of the axes a target is selected on, as a source, a manifest and
//! a diagnostic spell them.
//!
//! One spelling for the three places that read an axis by name: the `@target`
//! annotation, the `target::<axis>` value and a port's `when` table. A name
//! written in each would let one of them accept an axis the others do not
//! know.
//!
//! Reached as `axle_common::target::axis`.

/// The operating system: [`crate::target::Platform`].
pub const OS: &str = "os";
/// The processor architecture: [`crate::target::Arch`].
pub const ARCH: &str = "arch";
/// A processor feature. Named so it can be refused by name: no selection
/// is made on it.
pub const FEATURE: &str = "feature";
/// The axes a value can be read from, as a diagnostic lists them.
pub const READABLE: &str = "os, arch";
