//! String-content comparison lowering: `string == string` (`cmp_strings`), the
//! null-guarded `string | null == string` (`cmp_string_nullable`), and the
//! shared `__stringEquals` call (`string_equals`). All route through the
//! pure-Axle `__stringEquals(a, b) : bool`; the `cmp` dispatcher picks this path
//! when an operand is a `String` or a `Nullable<String>`.

use axle_common::abi::{mod_path, stdlib_symbol, stdlib_text};
use axle_hir::{CmpOp, HirType};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Value};
use axle_codegen_kernel::regions::{CondGuard, CondGuardLabels, GuardedEdge};

use super::Operands;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Content equality for `string == string` / `!=`: `__stringEquals(a, b)`,
/// negated for `!=`.
///
/// Load-bearing invariant: both operands are **non-null** `AxleString`
/// pointers. `__stringEquals` dereferences each operand immediately
/// (`strByteLen(a)` in `text.axle`), so a null operand would crash the runtime.
/// Safety rests on sema's assignability: `cmp` routes here only when
/// `unified_ty` is bare `String`, which sema stamps only for non-nullable
/// operands (a `Nullable<String>` is not assignable to `String` without an
/// explicit unwrap). An assignability rule that let a nullable key through, such
/// as in a monomorphised `HashMap<string, V>` compare, would need a null guard
/// before this point.
pub(super) fn cmp_strings<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    operands: Operands<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let eq = string_equals(cg, operands.lhs.value, operands.rhs.value)?;
    match op {
        CmpOp::Eq => Ok(eq.into()),
        CmpOp::NotEq => Ok(cg.ir().cond_not(eq, labels::LL_LNOT)?.into()),
        // Ordering on strings is rejected by sema (`is_ordered`).
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            Err(internal_err(msg::CMP_STRINGS_ORDERED_UNSUPPORTED))
        }
    }
}

/// Raw content equality `i1` for two **non-null** `AxleString` pointers, via
/// `__stringEquals`. The invariant of [`cmp_strings`] applies; the one site that
/// may hold a nullable `string`, [`cmp_string_nullable`], guards the call behind
/// a present check first.
pub(in crate::hir_codegen) fn string_equals<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: Value<'ctx>,
    b: Value<'ctx>,
) -> Result<Cond<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(mod_path::TEXT, stdlib_text::STRING_EQUALS);
    let bool_ty = cg.ir().bool_type();
    let args = CallArgs::new().and(a).and(b);
    let signature = args.fn_type(bool_ty)?;
    let func = cg.declare_shaped_fn(&symbol, signature)?;
    let site = cg.ir().call(func, &args, labels::LL_NOOP)?;
    Ok(Cond::assume(downcast::expect_int(
        cg.call_basic_value(site, msg::STRING_EQ_NATIVE_NO_VALUE)?,
        "__stringEquals returns bool",
    )?))
}

/// Whether the value handed to [`string_equals_maybe_null`] can be a null
/// pointer at run time.
///
/// Not a `bool`, because the answers are asymmetric: [`Self::NonNull`] on a
/// value that can be null dereferences null inside `__stringEquals`, and a bare
/// `false` at a call site does not say which was meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum StringNullability {
    /// The value is a live `AxleString`; no guard.
    NonNull,
    /// The value may be null; the compare runs behind a present check.
    MaybeNull,
}

impl StringNullability {
    /// Reads a sema stamp that spells the fact as a `bool`, so no lowerer
    /// carries the raw flag around.
    pub(in crate::hir_codegen) fn from_stamp(nullable: bool) -> Self {
        if nullable {
            Self::MaybeNull
        } else {
            Self::NonNull
        }
    }
}

/// Content equality against a `string` that **may** be null.
/// [`StringNullability::NonNull`] is a bare [`string_equals`];
/// [`StringNullability::MaybeNull`] guards the call behind a present check and
/// merges `false` on the absent edge, because `__stringEquals` dereferences both
/// operands.
///
/// `other` is always a non-null string. The match-arm lowerer calls this with a
/// scrutinee whose nullability sema stamped on the pattern and a literal that is
/// a static global; the guarded shape lives here, beside the call it protects.
pub(in crate::hir_codegen) fn string_equals_maybe_null<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Value<'ctx>,
    other: Value<'ctx>,
    nullability: StringNullability,
) -> Result<Cond<'ctx>, CodegenError> {
    if nullability == StringNullability::NonNull {
        return string_equals(cg, value, other);
    }
    let nptr = downcast::expect_ptr(value, "nullable string value is a pointer")?;
    let present = cg.ir().is_not_null(nptr, labels::LL_NULLABLE_IS_NULL)?;
    // A null operand is unequal to any string. The region owns both φ
    // predecessors: the comparison's exit (`string_equals` may branch) and the
    // block the skip edge leaves.
    let guard = CondGuard::open(
        &cg.ir(),
        present,
        GuardedEdge::WhenTrue,
        CondGuardLabels {
            work: labels::LL_NULLABLE_STREQ,
            join: labels::LL_NULLABLE_STREQ_MERGE,
        },
    )?;
    let eq = string_equals(cg, nptr.into(), other)?;
    Ok(guard.seal_cond(
        &cg.ir(),
        eq,
        cg.const_bool(false),
        labels::LL_NULLABLE_STREQ,
    )?)
}

/// `string | null == string` / `!=`: content comparison where the nullable side
/// may be a null pointer. `Some(i1)` when exactly one operand is
/// `Nullable<String>` and the other a non-null `String`; `None` otherwise (the
/// bare `null` literal is left to `cmp_pointers`). An absent operand is never
/// equal to a concrete string, so the call is guarded behind a present check and
/// the null path merges in "not equal".
pub(super) fn cmp_string_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    operands: Operands<'ctx, '_>,
) -> Result<Option<Value<'ctx>>, CodegenError> {
    let Operands { lhs, rhs } = operands;
    let is_nullable_string =
        |t: &HirType| matches!(t, HirType::Nullable(inner) if matches!(**inner, HirType::String));
    let (nptr, other) = if is_nullable_string(lhs.ty) && matches!(rhs.ty, HirType::String) {
        (lhs.value, rhs.value)
    } else if is_nullable_string(rhs.ty) && matches!(lhs.ty, HirType::String) {
        (rhs.value, lhs.value)
    } else {
        return Ok(None);
    };
    // Sema's `is_ordered` rejects `<` on strings, so only equality reaches here.
    let negated = match op {
        CmpOp::Eq => false,
        CmpOp::NotEq => true,
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => return Ok(None),
    };
    // Shared with the match-arm lowerer, so one guarded shape protects every
    // `__stringEquals` reachable from a nullable.
    let equal = string_equals_maybe_null(cg, nptr, other, StringNullability::MaybeNull)?;
    let res = if negated {
        cg.ir().cond_not(equal, labels::LL_LNOT)?
    } else {
        equal
    };
    Ok(Some(res.into()))
}
