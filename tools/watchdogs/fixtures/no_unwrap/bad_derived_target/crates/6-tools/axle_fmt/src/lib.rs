//! A violation in a crate no hand-written target list ever named.
//!
//! The gate's audited tree is derived from the workspace layout, so a crate
//! is covered the day it exists rather than the day somebody remembers to
//! add it. This fixture is the proof: `axle_fmt` was outside the eleven
//! paths the list carried, and an `.unwrap()` here was code no gate read.

/// An undocumented panic site, in a crate the list forgot.
pub fn width(kind: Option<u32>) -> u32 {
    kind.unwrap()
}
