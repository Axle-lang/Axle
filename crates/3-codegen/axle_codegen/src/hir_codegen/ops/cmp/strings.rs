//! String-content comparison lowering: `string == string`
//! (`cmp_strings`), the `string | null == string` null-guarded variant
//! (`cmp_string_nullable`), and the shared `__stringEquals` call
//! (`string_equals`). All route through the pure-Axle
//! `__stringEquals(a, b) : bool`; the `cmp` dispatcher in the parent
//! module picks this path when an operand is a `String` (or a
//! `Nullable<String>`).

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr, Diamond};
use axle_common::abi::{mod_path, stdlib_symbol, stdlib_text};
use axle_hir::{CmpOp, HirExpr, HirType};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::BasicValueEnum;
use inkwell::AddressSpace;

/// Content equality for `string == string` / `string != string`.
/// Calls the pure-Axle `__stringEquals(a, b) : bool` and negates the
/// `i1` result for `!=`.
///
/// Load-bearing invariant: both operands are **non-null** `AxleString`
/// pointers. `__stringEquals` dereferences each operand immediately
/// (`strByteLen(a)` in `text.axle`), so a null operand would crash the
/// runtime. Safety here rests entirely on sema's assignability
/// discipline: `cmp` routes to this path only when `unified_ty` is bare
/// `String`, and sema stamps `unified_ty = String` only for non-nullable
/// `string` operands (a `Nullable<String>` is not assignable to `String`
/// without an explicit unwrap, and a bare `String` is never null by
/// construction). Any future assignability rule that relaxed this — e.g.
/// a monomorphised `HashMap<string, V>` key compare that let a nullable
/// key through — would have to add a null guard before reaching here.
pub(super) fn cmp_strings<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let eq = string_equals(cg, l_raw, r_raw)?;
    match op {
        CmpOp::Eq => Ok(eq.into()),
        CmpOp::NotEq => Ok(cg.ir().not(eq, labels::LL_LNOT)?.into()),
        // Ordering on strings is rejected by sema (`is_ordered`).
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            Err(internal_err(msg::CMP_STRINGS_ORDERED_UNSUPPORTED))
        }
    }
}

/// Raw content equality `i1` for two **non-null** `AxleString` pointers,
/// via the pure-Axle `__stringEquals(a, b) : bool`. The null-discipline
/// invariant from [`cmp_strings`] applies: `__stringEquals` dereferences
/// each operand (`strByteLen`), so a null operand crashes. The only site
/// that may hold a nullable `string` — [`cmp_string_nullable`] — guards
/// the call behind a present check before reaching here.
fn string_equals<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(mod_path::TEXT, stdlib_text::STRING_EQUALS);
    let bool_ty = cg.context.bool_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let fn_ty = bool_ty.fn_type(
        &[
            BasicMetadataTypeEnum::PointerType(ptr_ty),
            BasicMetadataTypeEnum::PointerType(ptr_ty),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(&symbol, fn_ty)?;
    let site = cg.ir().call(func, &[a.into(), b.into()], labels::LL_NOOP)?;
    Ok(expect_int(
        cg.call_basic_value(site, msg::STRING_EQ_NATIVE_NO_VALUE.to_string())?,
        "__stringEquals returns bool",
    )?)
}

/// `string | null == string` / `!=` — content comparison where the
/// nullable side may be a null pointer. Returns `Some(i1)` when exactly
/// one operand is `Nullable<String>` and the other is a non-null
/// `String`; `None` otherwise (comparison against the bare `null`
/// literal is left to `cmp_pointers`, which a null-vs-pointer identity
/// check handles correctly). An absent (null) operand is never equal to
/// a concrete string, so the `__stringEquals` call is guarded behind a
/// present check and the null path merges in "not equal".
pub(super) fn cmp_string_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    l_raw: BasicValueEnum<'ctx>,
    r_raw: BasicValueEnum<'ctx>,
) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
    let is_nullable_string =
        |t: &HirType| matches!(t, HirType::Nullable(inner) if matches!(**inner, HirType::String));
    let (nptr, other) = if is_nullable_string(&lhs.ty) && matches!(rhs.ty, HirType::String) {
        (l_raw, r_raw)
    } else if is_nullable_string(&rhs.ty) && matches!(lhs.ty, HirType::String) {
        (r_raw, l_raw)
    } else {
        return Ok(None);
    };
    // Strings are unordered (sema's `is_ordered` rejects `<` on them), so
    // only equality reaches here.
    if !matches!(op, CmpOp::Eq | CmpOp::NotEq) {
        return Ok(None);
    }
    let nptr = expect_ptr(nptr, "nullable string operand is a pointer")?;
    let function = cg
        .ir()
        .insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let present = cg.ir().is_not_null(nptr, labels::LL_NULLABLE_IS_NULL)?;
    let entry = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let cmp_bb = cg.ir().append_in(function, labels::LL_NULLABLE_STREQ);
    let merge_bb = cg.ir().append_in(function, labels::LL_NULLABLE_STREQ_MERGE);
    cg.ir().cond_br(present, cmp_bb, merge_bb)?;
    // Present path: the receiver is non-null, so the content compare is
    // safe. Absent path skips straight to the merge as "not equal".
    cg.ir().position(cmp_bb);
    let eq = string_equals(cg, nptr.into(), other)?;
    let cmp_exit = cg
        .ir()
        .insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    cg.ir().br(merge_bb)?;
    cg.ir().position(merge_bb);
    let bool_ty = cg.context.bool_type();
    // The absent edge falls straight from `entry` into the merge as `false`;
    // the present edge carries the content compare — both always live.
    let joined = Diamond::seal(
        &cg.ir(),
        bool_ty.into(),
        (Some(bool_ty.const_zero().into()), Some(entry)),
        (Some(eq.into()), Some(cmp_exit)),
        labels::LL_NULLABLE_STREQ,
    )?;
    let equal = expect_int(joined, "nullable string-eq phi joins two i1 values")?;
    let res = match op {
        CmpOp::Eq => equal,
        _ => cg.ir().not(equal, labels::LL_LNOT)?,
    };
    Ok(Some(res.into()))
}
