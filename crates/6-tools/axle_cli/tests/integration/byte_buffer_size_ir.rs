//! IR-text guard: a one-byte element's buffer size carries no checked multiply.
//!
//! `emit_checked_total_bytes` routes every dynamic `count * sizeof(T)` through
//! `@llvm.umul.with.overflow.i64`, because a wrapping product sizes the buffer
//! for a small total while the header records the full count — a heap-corruption
//! primitive. For `sizeof(T) == 1` the product does not exist: the byte count is
//! the element count. The intrinsic, its overflow bit and the guard branch they
//! feed are then pure cost, and `-O1` runs no instcombine to remove them.
//!
//! The sample allocates one `i8[]` and one `i64[]` from the same non-literal
//! count, so a single module holds both the folded and the unfolded shape: the
//! `i64` multiply must remain, which is what stops the assertion from passing on
//! a codegen that simply stopped emitting the intrinsic.
//!
//! Read at `-O1` on the absolute count. Without the fold the module carries two
//! `umul.with.overflow` calls and the first assertion fails.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/byte_buffer_size_needs_no_multiply.axle";

fn module() -> String {
    let path = workspace_root().join(SAMPLE);
    emit_ir(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {SAMPLE}: {e}"))
}

/// Checked multiplies in the emitted module. Counted on the intrinsic's call
/// sites, not its declaration, which is emitted once regardless.
fn checked_multiplies(ir: &str) -> usize {
    ir.lines()
        .filter(|l| l.contains("call") && l.contains("umul.with.overflow"))
        .count()
}

/// One allocation of a one-byte element and one of an eight-byte element leave
/// exactly one checked multiply — the `i64` one.
#[test]
fn test_byte_element_buffer_size_emits_no_checked_multiply() {
    let ir = module();
    let n = checked_multiplies(&ir);
    assert_eq!(
        n, 1,
        "a `sizeof(T) == 1` buffer needs no product: the module should carry only \
         the `i64` allocation's multiply, found {n}:\n{ir}"
    );
}

/// The control half. If this ever reads zero the fold has stopped asking about
/// the element size and the assertion above would hold on a compiler that
/// under-allocates every dynamic buffer.
#[test]
fn test_word_element_buffer_size_keeps_its_checked_multiply() {
    let ir = module();
    assert!(
        checked_multiplies(&ir) >= 1,
        "an eight-byte element's count can overflow the product, so its checked \
         multiply is load-bearing and must stay:\n{ir}"
    );
}
