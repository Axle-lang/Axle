//! `compare(a, b) : i32` — three-way (`-1` / `0` / `+1`) ordering,
//! static-dispatched from the operand's compile-time type to the right
//! backend.
//!
//! Dispatched here at codegen rather than in sema for the same reason
//! `hash_key` is: the monomorphisation pass clones a generic body
//! verbatim and the `compare` call resolves to the right backend at
//! lowering time based on `args[0].ty` (concrete after sema's
//! instantiation pass). This is the enabler for a pure-Axle generic
//! `sort()` — a `.compareTo()` method would resolve on `TypeParam`
//! during the single generic type-check, so a name-resolved builtin is
//! the only clean path.
//!
//! Both operands share a type (the caller passes two `T` values), so
//! the dispatch keys off `args[0].ty` (with ownership wrappers peeled):
//!
//! | operand type                      | lowering                                     |
//! |-----------------------------------|----------------------------------------------|
//! | `i8` / `i16` / `i32` / `i64`      | two signed `icmp` → `zext(gt) - zext(lt)`    |
//! | `bool` / `char`                   | two unsigned `icmp` → `zext(gt) - zext(lt)`  |
//! | `f32` / `f64`                     | ordered `fcmp` with a NaN-last total order   |
//! | `string`                          | `__stringCompare(a, b) : i32` (pure-Axle)    |
//! | `User(_)` (class handle)          | `ptrtoint` → unsigned `icmp` (pointer identity) |
//!
//! Integers use two comparisons (`a>b`, `a<b`) each zero-extended to
//! `i32` and subtracted, yielding exactly `{-1, 0, +1}` with no branch.
//! Signedness follows the type — `HirType::scalar_signedness`, the same
//! answer every other lowerer reads. `bool` / `char`
//! are unsigned (a signed `i1` would read `true` as `-1`).
//!
//! Floats impose a **NaN-last total order**: a `NaN` sorts after every
//! non-NaN value and two `NaN`s compare equal. Without this, the plain
//! ordered predicates make `NaN` compare "equal" to everything, which
//! is not a total order and would corrupt a sort. `fcmp uno x, x` is
//! true iff `x` is `NaN`; `a` counts as greater when `a>b` OR (`a` is
//! `NaN` and `b` is not), and less when `a<b` OR (`b` is `NaN` and `a`
//! is not) — both-`NaN` selects neither, giving `0`.
//!
//! A `User(_)` class handle orders by pointer identity (see `three_way_ptr`)
//! so `compare` stays total for every element type a collection can hold. A
//! genuinely non-orderable operand (tuple, array, …) — which no `ArrayList<T>`
//! element instantiation produces — is rejected with a typed internal error.

use axle_codegen_kernel::{expect_float, expect_int, expect_ptr, Cond};
use axle_common::abi::{mod_path, stdlib_symbol, stdlib_text};
use axle_hir::{HirExpr, HirType, ScalarSignedness};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::BasicValueEnum;
use inkwell::{FloatPredicate, IntPredicate};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// Lower `compare(a, b) : i32` to a three-way ordering in `{-1, 0, +1}`.
///
/// # Errors
/// Returns a typed [`CodegenError`] on the wrong arity, a non-orderable
/// operand type, or an inkwell IR failure.
pub(super) fn lower_compare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (two operands) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(2)` check before this lowering runs.
    // Peel the ownership wrappers sema attaches to user bindings so the
    // dispatcher sees the underlying value type. `peel_hash_key` is the
    // single source of truth for the ownership-peel predicate (its ABI
    // representation is identical to the bare value), shared with the
    // sibling `hash_key` dispatcher.
    let arg_ty = args[0].ty.peel_hash_key().clone();
    let a = cg.lower_expr(&args[0])?;
    let b = cg.lower_expr(&args[1])?;
    match arg_ty {
        // `u32(4000000000) < u32(1)` is false and `i32(-294967296) < i32(1)`
        // is true over the very same 32 bits, so the predicate is the *type's*
        // to give and the width cannot give it.
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64 => three_way_int(cg, a, b, arg_ty.scalar_signedness()),
        // `bool` and `char` are not integers by `int_kind`, so they name their
        // predicate here: both are non-negative by construction.
        HirType::Bool | HirType::Char => three_way_int(cg, a, b, ScalarSignedness::Unsigned),
        HirType::F32 | HirType::F64 => three_way_float(cg, a, b),
        HirType::String => call_string_compare(cg, a, b),
        // A user-class handle compares by pointer identity — see
        // `three_way_ptr`. Keeps `compare` total for every collection
        // element type.
        HirType::User(_) => three_way_ptr(cg, a, b),
        other => Err(internal_err(msg::compare_unsupported_ty(other))),
    }
}

/// User-class handles compare by **pointer identity**: `ptrtoint` each
/// operand and order the addresses unsigned. This is a total order (distinct
/// `new T(...)` sites get distinct addresses) with no inherent meaning — the
/// same identity basis `hash_key` uses for a `User` key. It keeps `compare`
/// total for every element type a collection can hold, so monomorphising
/// `ArrayList<SomeClass>` (which pulls in the generic `sort()` body, calling
/// `compare` on the element) never fails codegen even when the class declares
/// no ordering. The resulting sort order is unspecified but stable within a
/// run; a class that wants a meaningful order sorts by a projected key.
fn three_way_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let a = expect_ptr(a, "compare user-class operand lowers to a pointer")?;
    let b = expect_ptr(b, "compare user-class operand lowers to a pointer")?;
    let i64_ty = cg.context.i64_type();
    let ai = cg.ir().ptr_to_int(a, i64_ty, labels::LL_NOOP)?;
    let bi = cg.ir().ptr_to_int(b, i64_ty, labels::LL_NOOP)?;
    let a_gt_b = cg
        .ir()
        .int_compare(IntPredicate::UGT, ai, bi, labels::LL_NOOP)?;
    let a_lt_b = cg
        .ir()
        .int_compare(IntPredicate::ULT, ai, bi, labels::LL_NOOP)?;
    three_way_from_flags(cg, a_gt_b, a_lt_b)
}

/// Two integer comparisons collapsed to `zext(a>b) - zext(a<b)`.
fn three_way_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let a = expect_int(a, "compare integer operand lowers to an int")?;
    let b = expect_int(b, "compare integer operand lowers to an int")?;
    let (gt, lt) = if signedness.is_signed() {
        (IntPredicate::SGT, IntPredicate::SLT)
    } else {
        (IntPredicate::UGT, IntPredicate::ULT)
    };
    let a_gt_b = cg.ir().int_compare(gt, a, b, labels::LL_NOOP)?;
    let a_lt_b = cg.ir().int_compare(lt, a, b, labels::LL_NOOP)?;
    three_way_from_flags(cg, a_gt_b, a_lt_b)
}

/// Ordered float comparison with a NaN-last total order (see the module
/// doc for the truth table).
fn three_way_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let a = expect_float(a, "compare float operand lowers to a float")?;
    let b = expect_float(b, "compare float operand lowers to a float")?;
    let ordered_gt = cg
        .ir()
        .float_compare(FloatPredicate::OGT, a, b, labels::LL_NOOP)?;
    let ordered_lt = cg
        .ir()
        .float_compare(FloatPredicate::OLT, a, b, labels::LL_NOOP)?;
    // `fcmp uno x, x` is true iff x is NaN.
    let a_nan = cg
        .ir()
        .float_compare(FloatPredicate::UNO, a, a, labels::LL_NOOP)?;
    let b_nan = cg
        .ir()
        .float_compare(FloatPredicate::UNO, b, b, labels::LL_NOOP)?;
    let not_a_nan = cg.ir().cond_not(a_nan, labels::LL_NOOP)?;
    let not_b_nan = cg.ir().cond_not(b_nan, labels::LL_NOOP)?;
    // a is NaN, b is not → a sorts after b; symmetric for b.
    let a_nan_only = cg.ir().cond_and(a_nan, not_b_nan, labels::LL_NOOP)?;
    let b_nan_only = cg.ir().cond_and(b_nan, not_a_nan, labels::LL_NOOP)?;
    let a_gt_b = cg.ir().cond_or(ordered_gt, a_nan_only, labels::LL_NOOP)?;
    let a_lt_b = cg.ir().cond_or(ordered_lt, b_nan_only, labels::LL_NOOP)?;
    three_way_from_flags(cg, a_gt_b, a_lt_b)
}

/// Fold two `i1` "greater" / "less" flags into an `i32` three-way
/// result: `zext(gt) - zext(lt)` ∈ `{-1, 0, +1}`.
fn three_way_from_flags<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a_gt_b: Cond<'ctx>,
    a_lt_b: Cond<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    // The two truths become numbers here and nowhere else: `(a > b) - (a < b)`
    // is the three-way result, and widening is what turns a predicate into the
    // `0` / `1` it contributes.
    let gt = cg
        .ir()
        .int_z_extend(a_gt_b.as_int(), i32_ty, labels::LL_NOOP)?;
    let lt = cg
        .ir()
        .int_z_extend(a_lt_b.as_int(), i32_ty, labels::LL_NOOP)?;
    Ok(cg.ir().int_sub(gt, lt, labels::LL_NOOP)?.into())
}

/// String ordering via the pure-Axle `__stringCompare(a, b) : i32`
/// (lexicographic byte comparison, `text/text.axle`). Both operands are
/// non-null `AxleString` pointers — `__stringCompare` dereferences each
/// immediately, so a null operand crashes; sema's assignability keeps a
/// bare `string` non-null by construction (same discipline as
/// `cmp_strings`).
fn call_string_compare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(mod_path::TEXT, stdlib_text::STRING_COMPARE);
    let i32_ty = cg.context.i32_type();
    let ptr_ty = cg.opaque_ptr_type();
    let fn_ty = i32_ty.fn_type(
        &[
            BasicMetadataTypeEnum::PointerType(ptr_ty),
            BasicMetadataTypeEnum::PointerType(ptr_ty),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(&symbol, fn_ty)?;
    let site = cg.ir().call(func, &[a.into(), b.into()], labels::LL_NOOP)?;
    cg.call_basic_value(site, msg::COMPARE_STRING_NATIVE_NO_VALUE.to_string())
}
