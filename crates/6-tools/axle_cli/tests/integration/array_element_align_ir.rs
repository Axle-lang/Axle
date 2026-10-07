//! The alignment an array's buffer claims, read off the IR.
//!
//! An element's alignment is not its byte count. Three `i32` fields are twelve
//! bytes and four-aligned, so the allocation of a `Triple[]` — and the memset
//! and memcpy the same buffer goes through, which take the same operand from
//! `layout::elem_align_bytes` — must say `align 4`. A view derived from the byte
//! size said `align 1`, which is sound and costs the allocation, every bulk op
//! through the buffer, and every load or store LLVM could otherwise widen.
//!
//! Read raw (`emit_ir_raw`): the operand is what codegen emitted, and the point
//! is what it emitted, not what the optimiser kept.

use std::path::Path;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// A `Triple[]` of four elements: twelve bytes each, plus the sixteen-byte
/// array header, is a sixty-four-byte request.
const SAMPLE: &str = "tests/samples/compile_pass/arrays/array_of_twelve_byte_structs.axle";

fn raw() -> String {
    let path = workspace_root().join(SAMPLE);
    emit_ir_raw(&path, OptLevel::O0)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(SAMPLE).display()))
}

/// The element is twelve bytes and four-aligned, and the emitted alignment says
/// so.
///
/// The **size** operand is deliberately not pinned: `emit_ir_raw` stops before
/// the pass pipeline folds `count * sizeof` into a literal, so the request reads
/// `@malloc(i64 %arr.size.add.val)` here and `@malloc(i64 64)` through
/// `--emit=llvm`. The alignment is codegen's own decision either way, which is
/// what this pins.
#[test]
fn test_a_twelve_byte_element_allocates_at_its_own_alignment() {
    let ir = raw();
    assert!(
        ir.contains("align 4 ptr @malloc("),
        "the `Triple[]` allocation did not claim align 4 — IR:\n{ir}"
    );
    assert!(
        !ir.contains("align 1 ptr @malloc("),
        "the `Triple[]` allocation claimed align 1 — IR:\n{ir}"
    );
}

/// Non-vacuity: the assertion above reads a request the compiler really made,
/// so a sample that stopped allocating would not pass it by accident.
#[test]
fn test_the_sample_really_allocates_a_buffer() {
    let ir = raw();
    assert!(
        ir.contains("ptr @malloc("),
        "the sample no longer allocates its buffer — IR:\n{ir}"
    );
}
