//! A violation in a crate no hand-written target list ever named.
//!
//! The gate's audited tree is derived from the workspace layout, so a crate
//! is covered the day it exists rather than the day somebody remembers to
//! add it. This fixture is the proof: `axle_fmt` was outside the eleven
//! paths the list carried, and a panic here was code no gate read.

/// A crash with no diagnostic, in a crate the list forgot.
pub fn width(kind: u32) -> u32 {
    match kind {
        0 => 4,
        _ => panic!("unknown indent kind"),
    }
}
