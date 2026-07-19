//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The `Direct` (read-only) vs `Alloca` (mutable / address-taken)
//! dispatch reads `HirParameter::slot_class`, computed by sema's
//! `slot_class_annotate` Phase 2 pass. Reading the stamped field
//! keeps the decision in sema and avoids re-walking the body in
//! codegen to recover mutability.
//!
//! **Invariant — a 1:1 LLVM-param ↔ `HirParameter` mapping.** This
//! binds *every* `f.params` entry against `llvm_fn.get_nth_param(i)`,
//! so it assumes the LLVM signature carries exactly `f.params.len()`
//! parameters. That is true only because the one place a signature is
//! *narrower* than `f.params` — a native handle-class ctor whose
//! synthetic `self` is stripped by [`super::declare::abi_param_slice`]
//! (`&f.params[1..]`) — is also skipped at body emission by
//! `ctx::program_codegen::should_skip_body_emission` (`f.is_native`),
//! so `bind_parameters` is never reached for it. If that skip ever
//! stops covering every self-stripped function, this mapping breaks and
//! reads the wrong LLVM slots; the `debug_assert_eq!` below pins it.

use crate::error::{internal_err, CodegenError};
use crate::hir_codegen::{slot, ProgramCodegen};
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
    debug_assert_eq!(
        llvm_fn.count_params() as usize,
        f.params.len() + env_slots,
        "bind_parameters assumes a 1:1 LLVM-param ↔ HirParameter mapping (plus the \
         optional trailing closure env slot); a self-stripped signature (native \
         handle-class ctor) must be skipped upstream by should_skip_body_emission \
         before reaching body emission"
    );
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
