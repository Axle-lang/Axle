//! `Namespace::name` resolution: an enum variant as a constant of the enum's
//! own layout. A path on a non-enum is an internal error, never a silent zero.

use axle_hir::TypeId;

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};

/// `ScopedPath { namespace, name }`: the variant's sema-stamped discriminant as
/// a constant of the enum's backing width.
///
/// The tag comes back wrapped in the enum's layout (`{ tag }` or
/// `{ tag, storage }`), not bare: the expression's HIR type is `User(<enum>)`,
/// and a bare integer would disagree with it at every consumer (store, argument,
/// return, field). It stays a constant, so comparisons fold.
pub(in crate::hir_codegen) fn scoped_path<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    namespace: TypeId,
    name: &str,
) -> Result<Value<'ctx>, CodegenError> {
    let Some((variants, backing)) = read::layout::enum_shape(cg, namespace) else {
        return Err(internal_err(msg::scoped_path_not_enum(namespace)));
    };
    let variant = variants
        .iter()
        .find(|v| v.name == name)
        .ok_or_else(|| internal_err(msg::scoped_path_unknown_variant(name, namespace)))?;
    let int_ty = cg
        .mcg
        .type_mapper
        .map(backing)?
        .as_int()
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(namespace)))?;
    // `const_exact` keeps a negative tag at the backing width, so a `match` arm
    // sees the same bit pattern.
    let tag = cg
        .ir()
        .const_exact(int_ty, i128::from(variant.discriminant))?;
    // The kernel asserts the tag-first layout shared with `enum_ctor`.
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(namespace)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(namespace)))?;
    Ok(types::tag_first_constant(enum_st, tag)?.into())
}
