//! Module-global definition — the raw inkwell plumbing for declaring
//! LLVM globals, kept out of the back-end's lowerers.
//!
//! Mechanism only: the kernel assembles the global a caller asks for
//! and stamps the linkage / storage class. *Which* globals a back-end
//! needs, and what invariants their contents obey, is the back-end's
//! decision — this module names no Axle concept.

use inkwell::module::{Linkage, Module};
use inkwell::types::{AnyType, BasicTypeEnum};
use inkwell::values::GlobalValue;
use inkwell::AddressSpace;

use crate::builder::{IrError, IrResult};

/// Get-or-define an `internal thread_local` global named `name` of type `ty`.
///
/// `internal` linkage keeps the symbol private to the module, so the
/// definition never collides with a like-named global in another
/// translation unit; `thread_local` gives each thread its own storage.
/// The caller is responsible for installing an initializer — inkwell
/// leaves a global without one as an external declaration.
///
/// Idempotent, exactly like the sibling
/// [`get_or_create_internal_global`](crate::get_or_create_internal_global):
/// a second call for the same `name` returns the global the first created.
/// A plain `add_global` would instead create a *second* global and let LLVM
/// rename it `name.1` — after which the site that reads the first and the
/// site that writes the second address two different thread-local slots,
/// with valid IR and no diagnostic. That is the whole failure this function
/// exists to close, so the get-or-define is not an optimisation.
///
/// Callers that link several modules into one binary get one *distinct*
/// global per module, which is the point of `internal` linkage but is
/// rarely what a shared runtime wants: check that assumption before
/// reaching for this.
///
/// # Errors
/// [`IrError::Shape`] when `name` already names a global of a different
/// value type, or one without thread-local storage — both are drifts
/// between two sites' idea of the same symbol, and handing back the
/// existing global would silently give the caller a slot it cannot use as
/// it intends (a wrong-typed load, or a slot shared across threads).
pub fn get_or_define_tls_global<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    ty: BasicTypeEnum<'ctx>,
) -> IrResult<GlobalValue<'ctx>> {
    if let Some(existing) = module.get_global(name) {
        if existing.get_value_type() != ty.as_any_type_enum() {
            return Err(IrError::Shape(
                "get_or_define_tls_global: global already created with a different type (drift)",
            ));
        }
        if !existing.is_thread_local() {
            return Err(IrError::Shape(
                "get_or_define_tls_global: global already created without thread_local storage (drift)",
            ));
        }
        return Ok(existing);
    }
    let g = module.add_global(ty, Some(AddressSpace::default()), name);
    g.set_linkage(Linkage::Internal);
    g.set_thread_local(true);
    Ok(g)
}
