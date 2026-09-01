//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The `Direct` (read-only) vs `Alloca` (mutable / address-taken)
//! dispatch reads `HirParameter::slot_class`, computed by sema's
//! `slot_class_annotate` Phase 2 pass. Reading the stamped field
//! keeps the decision in sema and avoids re-walking the body in
//! codegen to recover mutability.
//!
//! **Invariant — the bound slice is the declared slice.** Which HIR
//! parameters the LLVM signature carries is the receiver's ABI contract, read
//! through [`read::function::abi_params`]. This binds that same slice, in
//! order, against `llvm_fn.get_nth_param(i)`, so the slot a parameter binds to
//! is derived from the fact that decided whether the slot exists — not from a
//! separate predicate that happens to agree. A receiver the signature drops
//! (`SelfAbiKind::SynthesizedNotPassed`) is therefore absent from both sides,
//! and never shifts a user argument onto the wrong slot.

use crate::error::{internal_err, CodegenError};
use crate::hir_codegen::{read, slot, ProgramCodegen};
use axle_codegen_kernel::Addr;
use axle_hir::{HirFunction, SlotClass};

pub(super) fn bind_parameters<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    llvm_fn: inkwell::values::FunctionValue<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // A function-value target carries a synthetic **trailing** `ptr env`
    // (the closure ABI puts it last), so the user parameters keep LLVM
    // slots `0..n` and only the total count grows by the env slot. Stage 0
    // never reads the env; a later capture stage loads it from slot `n`.
    let env_slots = usize::from(f.closure_env.is_some());
    let abi_params = read::function::abi_params(f);
    debug_assert_eq!(
        llvm_fn.count_params() as usize,
        abi_params.len() + env_slots,
        "the LLVM signature carries exactly the ABI parameter slice plus the optional \
         trailing closure env slot; a divergence here means the declaration and the body \
         disagree about the receiver's ABI contract"
    );
    for (i, p) in abi_params.iter().enumerate() {
        let incoming = llvm_fn
            .get_nth_param(i as u32)
            .ok_or_else(|| internal_err(crate::error::msg::param_index_missing(i)))?;
        let s = match p.slot_class {
            // The alloca lives in the entry BB so mem2reg can sink
            // it at -O1+.
            SlotClass::Alloca => {
                let llvm_ty = cg.mcg.type_mapper.param_abi_type(&p.ty)?;
                let alloca = cg.entry_alloca_init(llvm_ty, incoming, &p.name)?;
                slot::ParamSlot::Alloca(Addr::assume(alloca, llvm_ty))
            }
            SlotClass::Direct => slot::ParamSlot::Direct(incoming),
        };
        cg.state.bindings.params.insert(p.id.0, s);
    }
    Ok(())
}
