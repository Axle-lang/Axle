//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The dispatch between `Direct` (read-only) and `Alloca`
//! (mutable / address-taken) follows
//! [`crate::hir_codegen::param_analysis::mutated_param_ids`].

use super::super::{param_analysis, slot, ProgramCodegen};
use crate::error::{internal_err, CodegenError};
use axle_hir::HirFunction;

pub(super) fn bind_parameters<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // Pre-scan the body once: any `Param(id)` that's the target of
    // an assignment-shape or operand of `&` needs a real alloca so
    // its mutated value / address survives. Everything else can
    // skip the alloca + store + load round-trip and live as a
    // direct SSA value, matching what mem2reg would do at -O1+.
    let mutated = param_analysis::mutated_param_ids(f);
    for (i, p) in f.params.iter().enumerate() {
        let incoming = llvm_fn
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(crate::error::msg::param_index_missing(i)))?;
        let s = if mutated.contains(&p.id.0) {
            // Audit L.3 (P-CG-06) + D-05: alloca lives in the entry
            // BB so mem2reg can sink it at -O1+.
            let llvm_ty = cg.type_mapper.map(&p.ty)?;
            let alloca = cg.entry_alloca_init(llvm_ty, incoming, &p.name)?;
            slot::ParamSlot::Alloca(alloca)
        } else {
            slot::ParamSlot::Direct(incoming)
        };
        cg.state.params.insert(p.id.0, s);
    }
    Ok(())
}
