//! What a value must become to occupy the slot it is written to.
//!
//! Split from [`super::assign`] because it is a different question: that module
//! decides *where* a write lands, this one decides whether what is being
//! written is what the slot holds — converting it for the one shape that has an
//! honest conversion, and refusing the one that has none.
//!
//! Anything unrecognised is handed back unconverted to the checked store, whose
//! type comparison refuses it. That is what keeps a new mismatch from being
//! waved through in silence.

use axle_codegen_llvm_kernel::ir::{Addr, Value};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Reconcile a value with the shape the slot it is written to actually holds.
///
/// * **An address held as an integer.** An async coroutine frame declares a
///   field at an integer width and the lowering stores the address that lives
///   there. `ptrtoint` is what that slot means, so it is what is emitted.
/// * **A buffer pointer into an inline array slot** is refused.
///   `promote_array_size` gives a `T[]` binding inline storage only when
///   `hir_builder::rebound` found no write to it in the body, so a pointer
///   reaching that slot is a re-binding the scan missed. Written through, it
///   would land over the array's first elements while every later read still
///   addressed the inline array.
pub(super) fn reconcile_store_shape<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    addr: Addr<'ctx>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    if v.repr() == addr.holds() {
        return Ok(v);
    }
    // Both named shapes write a pointer, so that is the outer question and the
    // slot's own shape is the inner one.
    if let Some(p) = v.as_pointer() {
        let slot = addr.holds();
        if let Some(int_ty) = slot.as_int() {
            return Ok(cg
                .ir()
                .ptr_to_int(p, int_ty, labels::LL_HANDLE_PTR_AS_INT)?
                .into());
        }
        if slot.as_array().is_some() {
            return Err(internal_err(msg::PROMOTED_ARRAY_SLOT_REBOUND));
        }
    }
    Ok(v)
}
