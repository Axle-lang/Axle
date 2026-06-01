//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The `Direct` (read-only) vs `Alloca` (mutable / address-taken)
//! dispatch reads `HirParameter::slot_class`, computed by sema's
//! `slot_class_annotate` Phase 2 pass. Reading the stamped field
//! keeps the decision in sema and avoids re-walking the body in
//! codegen to recover mutability.

use crate::error::{internal_err, CodegenError};
use crate::hir_codegen::{slot, ProgramCodegen};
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
            // The alloca lives in the entry BB so mem2reg can sink
            // it at -O1+.
            SlotClass::Alloca => {
                let llvm_ty = cg.mcg.type_mapper.param_abi_type(&p.ty)?;
                let alloca = cg.entry_alloca_init(llvm_ty, incoming, &p.name)?;
                slot::ParamSlot::Alloca(alloca)
            }
            SlotClass::Direct => slot::ParamSlot::Direct(incoming),
        };
        cg.state.bindings.params.insert(p.id.0, s);
    }
    Ok(())
}
