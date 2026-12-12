//! Facts stamped on a `HirLocal`. A binding the current function's table does not
//! carry (an out-of-range fixture id) answers with the field's safe default, so
//! every reader is total.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SlotClass;

use crate::ProgramCodegen;

/// The type the binding was declared with, or `None` for a binding the current
/// function's table does not carry.
pub(crate) fn declared_type(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> Option<HirType> {
    cg.current_local(id).map(|l| l.ty.clone())
}

/// Where the binding lives, stamped by sema's `slot_class::run`: a `Direct` SSA
/// value with no storage, or an entry-block alloca. A missing binding answers
/// `Alloca`, the shape a declaration always materialises.
pub(crate) fn slot_class(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> SlotClass {
    cg.current_local(id)
        .map_or(SlotClass::Alloca, |l| l.slot_class)
}

/// Whether the binding owns an `AxleString` a `#[axle_native]` shim returned, so
/// its slot is freed at every function exit (`hir_analyses::ffi_string_ownership`).
pub(crate) fn owns_ffi_string(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> bool {
    cg.current_local(id).is_some_and(|l| l.owns_ffi_string)
}

/// Whether a load of this binding materialises a statically non-null pointer
/// (`hir_analyses::load_abi_attrs`), so the load carries `!nonnull`.
pub(crate) fn load_is_nonnull(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> bool {
    cg.current_local(id).is_some_and(|l| l.load_nonnull)
}

/// Whether this binding is a `match` payload binder that took the scrutinee's
/// union field (`hir_passes::payload_binder_move`), so codegen clears that slot
/// when the arm body starts. A binding absent from the table answers `false`:
/// the scrutinee keeps the payload, the shape every read-only binder has.
pub(crate) fn binder_owns_payload(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> bool {
    cg.current_local(id).is_some_and(|l| l.binder_owns_payload)
}
