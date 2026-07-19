//! Module-global definition — the raw inkwell plumbing for declaring
//! LLVM globals, kept out of the back-end's lowerers.
//!
//! Mechanism only: the kernel assembles the global a caller asks for
//! and stamps the linkage / storage class. *Which* globals a back-end
//! needs, and what invariants their contents obey, is the back-end's
//! decision — this module names no Axle concept.

use inkwell::module::{Linkage, Module};
use inkwell::types::BasicTypeEnum;
use inkwell::values::GlobalValue;
use inkwell::AddressSpace;

/// Define an `internal thread_local` global named `name` of type `ty`.
///
/// `internal` linkage keeps the symbol private to the module, so the
/// definition never collides with a like-named global in another
/// translation unit; `thread_local` gives each thread its own storage.
/// The caller is responsible for installing an initializer — inkwell
/// leaves a global without one as an external declaration.
///
/// Callers that link several modules into one binary get one *distinct*
/// global per module, which is the point of `internal` linkage but is
/// rarely what a shared runtime wants: check that assumption before
/// reaching for this.
pub fn define_tls_global<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    ty: BasicTypeEnum<'ctx>,
) -> GlobalValue<'ctx> {
    let g = module.add_global(ty, Some(AddressSpace::default()), name);
    g.set_linkage(Linkage::Internal);
    g.set_thread_local(true);
    g
}
