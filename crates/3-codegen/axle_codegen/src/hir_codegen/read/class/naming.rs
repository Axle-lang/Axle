//! What a class *is* and what it is called — the provenance a lowerer branches
//! on and the names the runtime registries are keyed by.

use axle_hir::{FunctionId, HirTypeDef, TypeId};

use crate::hir_codegen::ProgramCodegen;

/// Whether `id` names a stdlib **handle** class: an instance is the `i64`
/// registry index the native side consumes, never a struct pointer. The single
/// answer to the question, so every consumer routes through one lookup.
pub(in crate::hir_codegen) fn is_stdlib_handle(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.stdlib_handle_classes.contains(&id)
}

/// The constructor of a stdlib handle class.
///
/// Nominated by the pass that synthesises the constructor, at the moment it
/// pushes the [`FunctionId`] into the class's `methods` — the only place that
/// knows by construction which entry is the constructor rather than a method
/// whose mangled symbol happens to end the same way. `None` for every
/// non-handle class, and for a handle class no constructor was registered for;
/// a consumer that needs one raises a typed internal error rather than
/// guessing, which is the difference between a diagnostic and a call into the
/// wrong FFI shim.
pub(in crate::hir_codegen) fn handle_ctor(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<FunctionId> {
    cg.type_def(id)
        .and_then(|d| d.class_facts())
        .and_then(|f| f.handle_ctor)
}

/// Whether `id` names a stdlib **exception** class, whose `TypeId` in this
/// compilation differs from the one the stdlib build gave it — so a `throw`
/// must route through the runtime's name→id registry for a `catch` to match
/// across the boundary.
fn is_stdlib_exception(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.stdlib_exception_classes.contains(&id)
}

/// The name of `class` when it is a stdlib exception — `None` for every other
/// class.
pub(in crate::hir_codegen) fn stdlib_exception_name<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    class: TypeId,
) -> Option<&'hir str> {
    if !is_stdlib_exception(cg, class) {
        return None;
    }
    exception_name(cg, class)
}

/// The declared name of `id` when it is an exception definition, for the
/// runtime's name→id registry lookup. `None` for every other type-def.
fn exception_name<'hir>(cg: &ProgramCodegen<'_, 'hir>, id: TypeId) -> Option<&'hir str> {
    match cg.type_def(id) {
        Some(HirTypeDef::Exception { name, .. }) => Some(name.as_str()),
        _ => None,
    }
}

/// The declared name of `id`, for any type-def that has one.
///
/// The identity a name gives is the one that survives being written into
/// LLVM metadata: a `TypeId` is minted in registration order *within one
/// compilation*, and the stdlib compiles each module separately before the
/// blobs are merged. Anything keyed on the id and emitted into the module
/// therefore means a different type after the merge. See
/// [`crate::labels::ll_tbaa_struct_node`].
fn type_name<'hir>(cg: &ProgramCodegen<'_, 'hir>, id: TypeId) -> Option<&'hir str> {
    match cg.type_def(id)? {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Alias { name, .. } => Some(name.as_str()),
    }
}

/// The identity of `id` that survives leaving this compilation:
/// `"std/net.SocketInputStream"` when sema knew the declaring module,
/// `"SocketInputStream"` when it did not.
///
/// A bare name is unique only by coincidence. Within one compilation the
/// coincidence is caught — [`TbaaTree::struct_node`] refuses a name already
/// bound to a different layout, and the second type falls back to the flat
/// scheme. Across compilations nothing catches it: the stdlib compiles each
/// module to its own bitcode blob and the blobs are merged, and LLVM unifies
/// metadata type nodes by name. The module the type was **declared** in is the
/// discriminator, and it is stamped by sema
/// ([`HirProgram::type_modules`](axle_hir::HirProgram::type_modules)) rather
/// than derived here, so every compilation that mints a label for one type
/// mints the same one.
pub(in crate::hir_codegen) fn qualified_name(
    cg: &ProgramCodegen<'_, '_>,
    id: TypeId,
) -> Option<String> {
    let name = type_name(cg, id)?;
    Some(match cg.hir.type_module(id) {
        Some(module) => format!("{module}.{name}"),
        None => name.to_string(),
    })
}

/// Whether `id` is a throwable type — the distinct circuit whose hierarchy is
/// rooted at `Exception`, which is never dispatched by reading its RTTI tag and
/// whose layout keeps `message` at offset 0 for the runtime `ExceptionPayload`
/// ABI.
pub(in crate::hir_codegen) fn is_throwable(cg: &ProgramCodegen<'_, '_>, id: TypeId) -> bool {
    cg.hir.class_is_throwable(id)
}
