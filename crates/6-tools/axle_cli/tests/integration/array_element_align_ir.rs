//! The alignment an array's buffer claims, read off the IR.
//!
//! An element's alignment is not its byte count. Three `i32` fields are twelve
//! bytes and four-aligned, and the bulk ops through a `Triple[]` take that
//! operand from `layout::elem_align_bytes`. A view derived from the byte size
//! said `align 1`, which is sound and costs every bulk op through the buffer
//! and every load or store LLVM could otherwise widen. The allocation itself
//! claims the allocators' guarantee (`limits::ALLOCATION_ALIGN`), which
//! covers the header at the base and so dominates the element's own alignment.
//!
//! Read raw (`emit_ir_raw`): the operand is what codegen emitted, and the point
//! is what it emitted, not what the optimiser kept.

use std::path::Path;

use axle_codegen::OptLevel;

use super::support::{call_needle, call_sites, emit_ir_raw, workspace_root};

/// A `Triple[]` of four elements: twelve bytes each, plus the sixteen-byte
/// array header, is a sixty-four-byte request.
const SAMPLE: &str = "tests/samples/compile_pass/arrays/array_of_twelve_byte_structs.axle";

fn raw() -> String {
    let path = workspace_root().join(SAMPLE);
    emit_ir_raw(&path, OptLevel::O0)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(SAMPLE).display()))
}

/// The buffer's base holds the `[capacity | length]` header, so the allocation
/// claims what every allocator hands back, not the twelve-byte element's four.
///
/// The **size** operand is not pinned here: the alignment is codegen's own
/// decision whatever the request folds to.
#[test]
fn test_a_twelve_byte_element_allocates_at_the_allocator_guarantee() {
    let ir = raw();
    let mut sites = call_sites(&ir, &call_needle("malloc"));
    sites.extend(call_sites(&ir, &call_needle("calloc")));
    assert!(
        !sites.is_empty(),
        "no `malloc` or `calloc` call site — IR:\n{ir}"
    );
    for site in &sites {
        assert!(
            site.contains("align 16 "),
            "the `Triple[]` allocation did not claim align 16: `{site}`"
        );
    }
}

/// Non-vacuity: the assertion above reads a request the compiler really made,
/// so a sample that stopped allocating would not pass it by accident.
#[test]
fn test_the_sample_really_allocates_a_buffer() {
    let ir = raw();
    assert!(
        ir.contains("ptr @malloc(") || ir.contains("ptr @calloc("),
        "the sample allocates no buffer — IR:\n{ir}"
    );
}
