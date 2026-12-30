//! Bind LLVM function parameters to per-function `ParamSlot`s.
//!
//! The `Direct` (read-only) vs `Alloca` (mutable / address-taken)
//! dispatch reads `HirParameter::slot_class`, computed by sema's
//! `slot_class` pass. Reading the stamped field
//! keeps the decision in sema and avoids re-walking the body in
//! codegen to recover mutability.
//!
//! ```text
//!  crosses as an address   ──► Alloca over the incoming pointer: it is the storage
//!  a value, Alloca         ──► spilled to an entry slot
//!  a value, Direct         ──► kept as the SSA value
//! ```
//!
//! **Invariant — the bound slice is the declared slice.** Which HIR
//! parameters the LLVM signature carries is the receiver's ABI contract, read
//! through [`read::function::abi_params`]. This binds that same slice, in
//! order, against `llvm_fn.get_nth_param(i)`, so the slot a parameter binds to
//! is derived from the fact that decided whether the slot exists — not from a
//! separate predicate that happens to agree. A receiver the signature drops
//! (`SelfAbiKind::SynthesizedNotPassed`) is therefore absent from both sides,
//! and never shifts a user argument onto the wrong slot.

use axle_hir_core::verdict::SlotClass;

use axle_hir::program::{HirFunction, HirParameter};

use axle_codegen_llvm_kernel::ir::{Addr, Function, Value};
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
        let slot = match AbiParam::declared(p).crosses_as_address() {
            true => slot_over_storage(cg, p, incoming)?,
            false => slot_of_value(cg, p, incoming)?,
        };
        cg.state.bindings.params.insert(p.id, slot);
    }
    Ok(())
}

/// The slot of a parameter whose incoming pointer is the storage itself: nothing is
/// spilled, so a read, a write in part and a whole-value store all reach it.
///
/// A stamped address on a `Direct` slot is a broken stamp: `slot_class` keeps such a
/// parameter in memory. A `T[N]` taken by value may carry either class, since its
/// address is a fact of the convention and not of the body.
fn slot_over_storage<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    p: &HirParameter,
    incoming: Value<'ctx>,
) -> Result<slot::ParamSlot<'ctx>, CodegenError> {
    let stamped = read::parameter::passing(p).is_through_pointer();
    if stamped && read::parameter::slot_class(p) == SlotClass::Direct {
        return Err(internal_err(msg::BY_ADDRESS_PARAM_DIRECT_SLOT));
    }
    let storage = downcast::expect_ptr(incoming, msg::BY_ADDRESS_PARAM_NOT_POINTER)?;
    let value_ty = cg.mcg.type_mapper.map(read::parameter::ty(p))?;
    Ok(slot::ParamSlot::Alloca(Addr::assume(storage, value_ty)))
}

/// The slot of a parameter that arrives as its value.
fn slot_of_value<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    p: &HirParameter,
    incoming: Value<'ctx>,
) -> Result<slot::ParamSlot<'ctx>, CodegenError> {
    match read::parameter::slot_class(p) {
        // The alloca lives in the entry block so mem2reg can sink it.
        SlotClass::Alloca => {
            let llvm_ty = cg.mcg.type_mapper.param_abi_type(AbiParam::declared(p))?;
            let spilled = cg.entry_alloca_init(llvm_ty, incoming, read::parameter::name(p))?;
            Ok(slot::ParamSlot::Alloca(spilled))
        }
        SlotClass::Direct => Ok(slot::ParamSlot::Direct(incoming)),
    }
}
