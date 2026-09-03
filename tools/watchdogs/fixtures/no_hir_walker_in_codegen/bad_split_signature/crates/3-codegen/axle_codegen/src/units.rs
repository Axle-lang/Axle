//! A fact derived from HIR shape in codegen, with the signature broken across
//! lines the way rustfmt breaks one past its width.
//!
//! The gate reads a signature, and where the formatter chose to break it is
//! not the author's decision — so a pattern that assumes one line is looking
//! for a shape that may never be written. `check_no_burst_builder.sh` passed
//! over a tree full of real violations for exactly this reason.

/// Derives a shape fact — the thing CONV-001 forbids codegen from doing.
fn loop_carries_a_memset_shape(
    block: &axle_hir::HirBlock,
    ctx: &crate::hir_codegen::ProgramCodegen<'_, '_>,
) -> bool {
    let _ = ctx;
    block.stmts.is_empty()
}
