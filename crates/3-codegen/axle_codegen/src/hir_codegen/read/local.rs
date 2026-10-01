//! Facts stamped on a `HirLocal` — where the binding lives and what its loads
//! and teardown entries carry.
//!
//! Read by the variable-declaration lowerer, the local-load path, and the
//! indexed-access dispatcher. A binding the current function's table does not
//! carry — a match-arm binder the declaration path never sees, an out-of-range
//! id a fixture can ship — answers with the field's own safe default rather
//! than panicking, so every reader is total.

use axle_hir::{LocalId, SlotClass};

use crate::hir_codegen::ProgramCodegen;

/// Where the binding's value lives — a `Direct` SSA value, or an entry-block
/// alloca read back through its slot.
///
/// Stamped by sema's `slot_class::run`. A `Direct` binding holds its
/// initialiser's SSA value with no storage at all; a missing binding answers
/// `Alloca`, the shape a declaration always materialises.
pub(in crate::hir_codegen) fn slot_class(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> SlotClass {
    cg.current_local(id)
        .map_or(SlotClass::Alloca, |l| l.slot_class)
}

/// Whether the binding owns an `AxleString` a `#[axle_native]` shim returned,
/// so its slot is registered for `axle_string_free` at every function exit
/// (`hir_analyses::ffi_string_ownership`).
pub(in crate::hir_codegen) fn owns_ffi_string(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> bool {
    cg.current_local(id).is_some_and(|l| l.owns_ffi_string)
}

/// Whether a load of this binding materialises a statically non-null pointer
/// (`hir_analyses::load_abi_attrs`), so the load carries `!nonnull`.
pub(in crate::hir_codegen) fn load_is_nonnull(cg: &ProgramCodegen<'_, '_>, id: LocalId) -> bool {
    cg.current_local(id).is_some_and(|l| l.load_nonnull)
}

/// The constant element count the binding's initialiser fixed (`T[N]` /
/// `T[N](v)` / `malloc<T>(N)`), or `None` when the buffer is dynamic or the
/// count is not a literal.
///
/// A surviving count names a single-assignment buffer: `hir_analyses::buf_count`
/// clears the stamp on every local the body re-binds.
pub(in crate::hir_codegen) fn static_buffer_count(
    cg: &ProgramCodegen<'_, '_>,
    id: LocalId,
) -> Option<u64> {
    cg.current_local(id).and_then(|l| l.static_buf_count)
}
