//! `Namespace::name` resolution — enum variants today,
//! associated constants reserved for future work.

use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum};

use axle_codegen_kernel::tag_first_constant;
use axle_hir::TypeId;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};

/// `ScopedPath { namespace, name }` — enum variant access.
///
/// Look up `name` in the enum's `variants` list and emit its
/// sema-stamped **discriminant** (the runtime tag) as a constant of the
/// enum's **backing** integer width. Codegen only transcribes the value
/// sema decided — it never re-derives it from the variant's position.
///
/// The tag is returned **in the enum's own layout**, not bare. An
/// expression's value carries the LLVM type of its HIR type, and this
/// expression's HIR type is `User(<enum>)`, whose layout is the named struct
/// — `{ tag }` for a payload-free enum, `{ tag, storage }` for one with
/// payloads. Handing back the bare integer instead would make this the single
/// expression in codegen whose value type disagrees with its stamped type, and
/// every consumer would owe it a repair: a store into an enum-typed slot, a
/// call argument, a return, a field of a struct literal. That debt is not
/// payable once — it is owed again by each boundary added afterwards, and a
/// boundary that forgets it hands a `{ i32 }` slot a bare `i32`. Paying it at
/// the producer is what makes the question stop being asked.
///
/// A constant, so the value stays usable where an instruction is not — the
/// operand of a constant store, an aggregate initialiser — and so the tag a
/// comparison reads back folds away instead of surviving as a round trip.
///
/// Associated constants on a non-enum (`SomeClass::CONST_NAME`)
/// are still future work; that path surfaces as an internal error
/// rather than silently returning zero.
pub(in crate::hir_codegen) fn scoped_path<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    namespace: TypeId,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let Some((variants, backing)) = read::layout::enum_shape(cg, namespace) else {
        return Err(internal_err(msg::scoped_path_not_enum(namespace)));
    };
    let variant = variants
        .iter()
        .find(|v| v.name == name)
        .ok_or_else(|| internal_err(msg::scoped_path_unknown_variant(name, namespace)))?;
    let BasicTypeEnum::IntType(int_ty) = cg.mcg.type_mapper.map(backing)? else {
        return Err(internal_err(msg::enum_backing_not_int(namespace)));
    };
    // `discriminant as u64` reinterprets a negative tag's two's-complement
    // bits; `const_int` truncates to the backing width, so the comparison
    // against this variant in `match` sees the same bit pattern.
    let tag = cg
        .ir()
        .const_exact(int_ty, i128::from(variant.discriminant))?;
    // An enum is the kernel's tag-first aggregate: field 0 is the
    // discriminant, anything after it the payload union a variant named
    // without arguments does not write. The layout is asserted there rather
    // than re-spelled here, so the shape this produces and the shape
    // `enum_ctor` writes into cannot drift apart.
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(namespace.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(namespace)))?;
    Ok(tag_first_constant(enum_st, tag)?.as_basic_value_enum())
}
