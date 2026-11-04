//! What a class *is* and what it is called — the provenance a lowerer branches
//! on and the names the runtime registries are keyed by.

use axle_hir::{FunctionId, HirTypeDef, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// Whether `id` names a stdlib **handle** class, whose instance is the `i64`
/// registry index the native side consumes, never a struct pointer.
pub(in crate::hir_codegen) fn is_stdlib_handle(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.stdlib_handle_classes.contains(&id)
}

/// Whether `id` is a class that owns its heap allocation: a user or stdlib
/// class that is not a handle. Its element slot is freed even when the class
/// declares no destructor.
///
/// The answer is `axle_hir::ty::is_heap_class`, the single home of the rule;
/// this door only supplies the program's type table and handle set.
pub(in crate::hir_codegen) fn is_heap_class(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    axle_hir::ty::is_heap_class(cg.hir.types.as_slice(), &cg.hir.stdlib_handle_classes, id)
}

/// The constructor of a stdlib handle class, nominated by the pass that
/// synthesises it as it pushes the [`FunctionId`] into the class's `methods`:
/// the only place that knows which entry is the constructor rather than a method
/// whose mangled symbol happens to end the same way. `None` for a non-handle
/// class or one with no registered constructor; a consumer that needs one raises
/// an internal error instead of guessing, which would call the wrong FFI shim.
pub(in crate::hir_codegen) fn handle_ctor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.type_def(id)
        .and_then(|d| d.class_facts())
        .and_then(|f| f.handle_ctor)
}

/// Whether `id` names a stdlib **exception** class, whose `TypeId` here differs
/// from the stdlib build's, so a `throw` routes through the runtime's name→id
/// registry for a `catch` to match across the boundary.
fn is_stdlib_exception(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.stdlib_exception_classes.contains(&id)
}

/// The name of `class` when it is a stdlib exception, else `None`.
pub(in crate::hir_codegen) fn stdlib_exception_name<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    class: TypeId,
) -> Option<&'hir str> {
    if !is_stdlib_exception(cg, class) {
        return None;
    }
    exception_name(cg, class)
}

/// The declared name of `id` when it is an exception definition, else `None`.
fn exception_name<'hir>(cg: &ProgramCodegen<'_, 'hir>, id: TypeId) -> Option<&'hir str> {
    match cg.type_def(id) {
        Some(HirTypeDef::Exception { name, .. }) => Some(name.as_str()),
        _ => None,
    }
}

/// The identity of `id` that survives leaving this compilation:
/// `"std/net.SocketInputStream"` when sema knew the declaring module,
/// `"SocketInputStream"` when it did not.
///
/// A `TypeId` is per compilation and the stdlib's modules are compiled apart then
/// merged, so only a name can be written into LLVM metadata (see
/// [`crate::labels::ll_tbaa_struct_node`]). A bare name is unique only by
/// coincidence: [`TbaaTree::struct_node`] catches a clash within one
/// compilation, nothing catches it across the merge, where LLVM unifies type
/// nodes by name. The declaring module, stamped by sema
/// ([`HirProgram::type_modules`](axle_hir::HirProgram::type_modules)), is the
/// discriminator, so every compilation mints the same label for one type.
pub(in crate::hir_codegen) fn qualified_name(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<String> {
    let name = cg.type_def(id)?.name();
    Some(match cg.hir.type_module(id) {
        Some(module) => format!("{module}.{name}"),
        None => name.to_string(),
    })
}

/// Whether `id` is a throwable type: the hierarchy rooted at `Exception`, whose
/// layout keeps `message` at offset 0 for the runtime `ExceptionPayload` ABI and
/// whose tag therefore trails the user fields.
pub(in crate::hir_codegen) fn is_throwable(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.class_is_throwable(id)
}
