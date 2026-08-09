//! Fixture: the legitimate call-site forms. Must be accepted.

use crate::labels::{ll_ctlz_intrinsic, LL_INTR_ASSUME};
use axle_common::abi::symbol;

fn count_leading_zeros(cg: &mut ProgramCodegen, bits: u32) -> Result<(), CodegenError> {
    // The name comes from the table; the site names it. A comment may
    // still spell "__axle_arena_allocate" or "llvm.ctlz.i64" — documentation
    // is not a declaration.
    let assume = cg.declare_intrinsic(LL_INTR_ASSUME)?;
    let ctlz = cg.declare_intrinsic(&ll_ctlz_intrinsic(bits))?;
    let alloc = cg.declare_runtime_fn(symbol::ARENA_ALLOCATE)?;
    Ok(())
}
