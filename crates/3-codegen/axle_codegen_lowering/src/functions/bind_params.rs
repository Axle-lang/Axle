//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The `Direct` (read-only) vs `Alloca` (mutable / address-taken)
//! dispatch reads `HirParameter::slot_class`, computed by sema's
//! `slot_class` pass. Reading the stamped field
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

use axle_hir_core::verdict::{ParamPassing, SlotClass};

use axle_hir::program::HirFunction;

use axle_codegen_llvm_kernel::ir::{Addr, Function};
use axle_codegen_llvm_kernel::{calls, downcast};

use crate::error::{internal_err, msg, CodegenError};
use crate::types::{AbiParam, FailShape};
use crate::{read, slot, ProgramCodegen};

pub(super) fn bind_parameters<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    llvm_fn: Function<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // A function-value target carries a synthetic **trailing** `ptr env`
    // (the closure ABI puts it last), so the user parameters keep LLVM
    // slots `0..n` and only the total count grows by the env slot. The body
    // reads captures through it at slot `n`.
    let env_slots = usize::from(read::function::closure_env(f).is_some());

    // The failure record trails for the same reason and never
    // meets the env: a function this signature tags takes no environment.
    let fail_slots = usize::from(read::function::fail_shape(cg, f) == FailShape::Tagged);
    let abi_params = read::function::abi_params(f);
    debug_assert_eq!(
        llvm_fn.param_count() as usize,
        abi_params.len() + env_slots + fail_slots,
        "the LLVM signature carries exactly the ABI parameter slice plus the optional \
         trailing closure env and failure record slots; a divergence here means the \
         declaration and the body disagree about the receiver's ABI contract"
    );

    for (i, p) in abi_params.iter().enumerate() {
        let incoming = calls::nth_param(llvm_fn, i)?;
        let s = match (read::parameter::passing(p), p.slot_class) {
            // The alloca lives in the entry BB so mem2reg can sink
            // it at -O2+.
            (ParamPassing::ByValue, SlotClass::Alloca) => {
                let llvm_ty = cg.mcg.type_mapper.param_abi_type(AbiParam::declared(p))?;
                slot::ParamSlot::Alloca(cg.entry_alloca_init(llvm_ty, incoming, &p.name)?)
            }
            (ParamPassing::ByValue, SlotClass::Direct) => slot::ParamSlot::Direct(incoming),
            // The incoming pointer is the storage itself: nothing is spilled.
            // For a `mut` struct a read, a field write and a whole-value store
            // all reach the caller's value; a read-only one is the caller's copy
            // for this call, which sema proved the body never writes.
            (ParamPassing::ByAddress | ParamPassing::ByReadOnlyAddress, SlotClass::Alloca) => {
                let storage = downcast::expect_ptr(incoming, msg::BY_ADDRESS_PARAM_NOT_POINTER)?;
                let value_ty = cg.mcg.type_mapper.map(&p.ty)?;
                slot::ParamSlot::Alloca(Addr::assume(storage, value_ty))
            }
            (ParamPassing::ByAddress | ParamPassing::ByReadOnlyAddress, SlotClass::Direct) => {
                return Err(internal_err(msg::BY_ADDRESS_PARAM_DIRECT_SLOT));
            }
        };
        cg.state.bindings.params.insert(p.id.0, s);
    }

    Ok(())
}
