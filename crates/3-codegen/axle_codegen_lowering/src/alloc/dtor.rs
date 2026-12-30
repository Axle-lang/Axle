//! The one emitter of a class destructor call.
//!
//! Five unrelated sites tear a class instance down — a scope exit
//! (`stmt/cleanup.rs`), an array-slot or displaced-container walk
//! (`alloc/array_free.rs`), the last strong drop of a `Shared<T>`
//! (`alloc/refcount/`), the runtime's cancel descriptor for a machine
//! result (`concurrency/frame/coro_create.rs`), and a spawn thunk's release of a
//! `Thread` entry's discarded result (`concurrency/launch/discard.rs`). Each emits
//! `<class>::__dtor(ptr)` with the same operand and the same label, and the
//! two-step behind it — read the registry, resolve the id, decide what an
//! absent entry means — is written once here rather than at each of the five.
//!
//! What differs between them is only that last part, and it is the part that
//! must not be improvised: for four of them a class without a destructor is
//! the ordinary POD case and the call is simply not emitted; for the scope
//! exit it is a sema/codegen drift, because sema stamped a `StackDtor` naming
//! a class it believed had one. So the policy on absence is the *name* of the
//! function you call, not an `if` written at the site — [`emit_if_any`] and
//! [`emit_required`] read as what they mean, and neither can be reached by
//! accident from the other's context.
//!
//! The name also says how well the class is known. A `StackDtor` names the
//! object's own class; every other site only has the type of the owner, and goes
//! through the teardown that asks the object when a subclass has more to release.
//!
//! Entry: a class `TypeId` and a live instance pointer. Exit: at most one
//! call, emitted at the builder's current position, never a terminator.

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::ir::Pointer;
use axle_codegen_llvm_kernel::types::PointerRepr;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::{read, ProgramCodegen};

/// Tear down the object at `ptr`, owned under the type `class`. The object may be of a
/// subclass: the destructor that runs is the one of its own class. Nothing is emitted
/// when tearing it down runs nothing.
///
/// The absence is the POD class — the dominant case, and not a diagnostic.
pub(crate) fn emit_if_any<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    class: TypeId,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    match read::class::object_teardown(cg, class) {
        Some(fid) => emit(cg, fid, ptr),
        None => Ok(()),
    }
}

/// Emit `<class>::__dtor(ptr)` over an object of exactly `class`, raising a typed
/// internal error when `class` registers none.
///
/// For a caller reached *because* sema stamped a teardown naming this class,
/// an absent entry is not the POD case — it is the two phases disagreeing
/// about the same class, and the diagnostic says so rather than silently
/// skipping a destructor the program was compiled expecting to run.
pub(crate) fn emit_required<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    class: TypeId,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let fid = read::class::destructor(cg, class)
        .ok_or_else(|| internal_err(msg::stack_dtor_no_destructor(class)))?;
    emit(cg, fid, ptr)
}

/// The call itself, once. Both entry points above differ only in what they do
/// when there is no destructor to name.
fn emit<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    dtor: FunctionId,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let dtor_fn = cg.resolve_function(dtor)?;
    cg.ir().call(
        dtor_fn,
        &CallArgs::new().and(ptr),
        labels::LL_REFCOUNT_DTOR_CALL,
    )?;
    Ok(())
}

/// What tears down an object owned under the type `class`, as a raw function pointer
/// for a runtime descriptor. A null pointer when there is none, or no class at all.
///
/// The runtime branches on the null itself — `axle_coro_cancel` skips the
/// call — so an absent destructor and an absent class are one answer here, in
/// the shape the ABI already expects.
pub(crate) fn fn_ptr_or_null<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    class: Option<TypeId>,
    ptr_ty: PointerRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    match class.and_then(|c| read::class::object_teardown(cg, c)) {
        Some(fid) => Ok(cg.resolve_function(fid)?.address()),
        None => Ok(ptr_ty.const_null()),
    }
}
