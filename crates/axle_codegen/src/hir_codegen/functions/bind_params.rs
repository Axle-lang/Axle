//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The `Direct` (read-only) vs `Alloca` (mutable / address-taken)
//! dispatch reads `HirParameter::slot_class`, computed by sema's
//! `slot_class_annotate` Phase 2 pass. The previous re-walk via
//! `param_analysis::mutated_param_ids` (since deleted) duplicated
//! analysis sema already does — moving the decision to sema keeps
//! the responsibility line clean and avoids the second walk.

use super::super::{slot, ProgramCodegen};
use crate::error::{internal_err, CodegenError};
use axle_hir::{HirFunction, SlotClass};

pub(super) fn bind_parameters<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    for (i, p) in f.params.iter().enumerate() {
        let incoming = llvm_fn
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(crate::error::msg::param_index_missing(i)))?;
        let s = match p.slot_class {
            // Audit L.3 (P-CG-06) + D-05: alloca lives in the entry
            // BB so mem2reg can sink it at -O1+.
            SlotClass::Alloca => {
                let llvm_ty = cg.mcg.type_mapper.map(&p.ty)?;
                let alloca = cg.entry_alloca_init(llvm_ty, incoming, &p.name)?;
                slot::ParamSlot::Alloca(alloca)
            }
            SlotClass::Direct => slot::ParamSlot::Direct(incoming),
        };
        cg.state.params.insert(p.id.0, s);
    }
    Ok(())
}
