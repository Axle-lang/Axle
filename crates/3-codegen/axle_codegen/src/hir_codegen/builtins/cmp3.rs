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

use axle_common::abi::{mod_path, stdlib_symbol, stdlib_text};
use axle_common::IntBits;
use axle_hir::{HirExpr, HirType, ScalarSignedness};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::{FloatCmp, IntCmp, OrderRel, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Value};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// Lower `compare(a, b) : i32` to a three-way ordering in `{-1, 0, +1}`.
///
/// # Errors
/// Returns a typed [`CodegenError`] on the wrong arity, a non-orderable
/// operand type, or an IR-assembly failure.
pub(super) fn lower_compare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // Arity (two operands) is guaranteed by the dispatcher's `Arity::Exact(2)`
    // check. Peel the ownership wrappers sema attaches to user bindings so the
    // dispatcher sees the underlying value type; the ABI representation is
    // identical, so the peel is shared with `hash_key` / `sortKey`.
    let arg_ty = args[0].ty.peel_ownership();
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
        // element type. A trait-typed value is the same pointer, whatever
        // contract it is viewed through.
        HirType::User(_) | HirType::TraitObject { .. } => three_way_ptr(cg, a, b),
        // Every other variant has no total order; naming them makes a new
        // `HirType` a compile error here.
        HirType::Unit
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => Err(internal_err(msg::compare_unsupported_ty(arg_ty))),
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
    a: Value<'ctx>,
    b: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let a = downcast::expect_ptr(a, msg::COMPARE_USER_CLASS_OPERAND_LOWERS_TO_A_POINTER)?;
    let b = downcast::expect_ptr(b, msg::COMPARE_USER_CLASS_OPERAND_LOWERS_TO_A_POINTER)?;
    let i64_ty = cg.types().int(IntBits::B64);
    let ai = cg.ir().ptr_to_int(a, i64_ty, labels::LL_NOOP)?;
    let bi = cg.ir().ptr_to_int(b, i64_ty, labels::LL_NOOP)?;
    let a_gt_b = cg
        .ir()
        .int_compare(IntCmp::unsigned(OrderRel::Gt), ai, bi, labels::LL_NOOP)?;
    let a_lt_b = cg
        .ir()
        .int_compare(IntCmp::unsigned(OrderRel::Lt), ai, bi, labels::LL_NOOP)?;
    three_way_from_flags(cg, a_gt_b, a_lt_b)
}

/// Two integer comparisons collapsed to `zext(a>b) - zext(a<b)`.
fn three_way_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: Value<'ctx>,
    b: Value<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let a = downcast::expect_int(a, msg::COMPARE_INTEGER_OPERAND_LOWERS_TO_AN_INT)?;
    let b = downcast::expect_int(b, msg::COMPARE_INTEGER_OPERAND_LOWERS_TO_AN_INT)?;
    let of = Signedness::from_signed(signedness.is_signed());
    let gt = IntCmp::ordered(OrderRel::Gt, of);
    let lt = IntCmp::ordered(OrderRel::Lt, of);
    let a_gt_b = cg.ir().int_compare(gt, a, b, labels::LL_NOOP)?;
    let a_lt_b = cg.ir().int_compare(lt, a, b, labels::LL_NOOP)?;
    three_way_from_flags(cg, a_gt_b, a_lt_b)
}

/// Ordered float comparison with a NaN-last total order (see the module
/// doc for the truth table).
fn three_way_float<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    a: Value<'ctx>,
    b: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let a = downcast::expect_float(a, msg::COMPARE_FLOAT_OPERAND_LOWERS_TO_A_FLOAT)?;
    let b = downcast::expect_float(b, msg::COMPARE_FLOAT_OPERAND_LOWERS_TO_A_FLOAT)?;
    let ordered_gt = cg.ir().float_compare(FloatCmp::Gt, a, b, labels::LL_NOOP)?;
    let ordered_lt = cg.ir().float_compare(FloatCmp::Lt, a, b, labels::LL_NOOP)?;
    // `fcmp uno x, x` is true iff x is NaN.
    let a_nan = cg
        .ir()
        .float_compare(FloatCmp::IsNan, a, a, labels::LL_NOOP)?;
    let b_nan = cg
        .ir()
        .float_compare(FloatCmp::IsNan, b, b, labels::LL_NOOP)?;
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
) -> Result<Value<'ctx>, CodegenError> {
    let i32_ty = cg.types().int(IntBits::B32);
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
    a: Value<'ctx>,
    b: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(mod_path::TEXT, stdlib_text::STRING_COMPARE);
    let i32_ty = cg.types().int(IntBits::B32);
    let args = CallArgs::new().and(a).and(b);
    let signature = args.fn_type(i32_ty)?;
    let func = cg.declare_shaped_fn(&symbol, signature)?;
    let site = cg.ir().call(func, &args, labels::LL_NOOP)?;
    cg.call_basic_value(site, msg::COMPARE_STRING_NATIVE_NO_VALUE)
}
