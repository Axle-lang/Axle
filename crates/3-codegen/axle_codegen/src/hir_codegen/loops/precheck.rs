//! Hoisted loop bounds prechecks — the once-per-loop `bound <= arr.length`
//! trap emitted in a loop's preheader, shared by the `for-of` range engine
//! and the `while` / `for` builder.
//!
//! Sema (`hir_analyses::loop_bounds_hoist`) has already proved the bound
//! loop-invariant and every candidate `arr[i]` covered by it, flipping
//! those guards to `Elided`. This just transcribes the check (CONV-001).

use axle_hir::{HirBoundsPrecheck, HirType};

use axle_codegen_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_kernel::downcast;

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::{mem, numeric, runtime_call};
use crate::labels;

/// Emit `if (bound > arr.length) axle_panic_oob(bound, length)` for each
/// stamped precheck, in the current (preheader) block. Each guard positions
/// the builder on its `ok` block, so the last one is where the caller then
/// branches into the loop header.
///
/// A **signed** compare (`bound sgt length`) is deliberate: the exclusive
/// bound covers every index `i < bound`, an empty / negative bound accesses
/// nothing and must not trap, and `bound <= length` (length `>= 0`) leaves
/// it unguarded.
pub(in crate::hir_codegen) fn emit_bounds_prechecks<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    prechecks: &[HirBoundsPrecheck],
) -> Result<(), CodegenError> {
    for pc in prechecks {
        let bound = cg.lower_expr(&pc.bound)?;
        let bound = numeric::coerce_numeric(cg, bound, &HirType::I64)?;
        let bound = downcast::expect_int(bound, "loop upper bound is an integer")?;
        // The same length source the per-iteration guard would have read,
        // stamped on the precheck by the pass that removed that guard.
        let len = mem::stamped_array_len(cg, &pc.receiver, pc.len_source)?;
        let bad = cg.ir().int_compare(
            IntCmp::signed(OrderRel::Gt),
            bound,
            len,
            labels::LL_IDX_BOUNDS_CMP,
        )?;
        runtime_call::emit_oob_guard(
            cg,
            bad,
            bound,
            len,
            labels::LL_IDX_BOUNDS_PANIC,
            labels::LL_IDX_BOUNDS_OK,
            labels::LL_IDX_BOUNDS_CALL,
        )?;
    }
    Ok(())
}
