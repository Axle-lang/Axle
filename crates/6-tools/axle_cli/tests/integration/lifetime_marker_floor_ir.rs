//! Stack-slot lifetime markers exist only where something can consume them.
//!
//! `llvm.lifetime.start` / `.end` feed the machine code generator's stack
//! colouring, which does not run at the `-O0` floor. A pair emitted there is
//! instruction noise on every alloca, so the floor carries none; `-O1` and above
//! keep them.
//!
//! Read raw (`emit_ir_raw`): the markers are what codegen emitted, and the point
//! is the emission decision, not what the pipeline kept.

use std::path::Path;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// A function with stack locals, so the module has allocas to bracket.
const SAMPLE: &str = "tests/samples/compile_pass/arrays/array_of_twelve_byte_structs.axle";

fn raw_at(level: OptLevel) -> String {
    let path = workspace_root().join(SAMPLE);
    emit_ir_raw(&path, level)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(SAMPLE).display()))
}

#[test]
fn test_lifetime_markers_floor_emits_none() {
    let ir = raw_at(OptLevel::O0);
    assert!(
        ir.contains("alloca"),
        "the sample must hold allocas, or the absence below proves nothing — IR:\n{ir}"
    );
    assert!(
        !ir.contains("llvm.lifetime"),
        "-O0 must not emit lifetime markers — IR:\n{ir}"
    );
}

/// Non-vacuity: the same sample at `-O1` does carry the markers, so the floor's
/// absence is the gate and not a sample that never had any.
#[test]
fn test_lifetime_markers_above_floor_are_kept() {
    let ir = raw_at(OptLevel::O1);
    assert!(
        ir.contains("llvm.lifetime.start") && ir.contains("llvm.lifetime.end"),
        "-O1 must keep the start/end pair — IR:\n{ir}"
    );
}
