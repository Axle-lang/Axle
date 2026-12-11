//! Comparison op lowering: the [`cmp()`] dispatcher, the numeric [`scalar_cmp`]
//! core, and the pointer-pair [`cmp_pointers`] path. Nullable-operand and
//! string-content comparisons live in the [`nullable`] / [`strings`]
//! submodules.

mod nullable;
pub(in crate::hir_codegen) mod strings;

use axle_common::IntBits;
use axle_hir::{CmpOp, HirCmpBinary, HirType, ScalarSignedness};

use axle_codegen_llvm_kernel::compare::{FloatCmp, IntCmp, OrderRel};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{FnBuilder, Int, Value};
use axle_codegen_llvm_kernel::types::IntRepr;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::{aggregates, read, ProgramCodegen};
use crate::labels;

/// One side of a comparison: the sema-stamped type of the operand and the value
/// it lowered to.
///
/// They travel together so a lowering cannot read one operand's type against the
/// other's value, which nothing would catch since both sides share Rust types.
///
/// Pairing also stops the *value's* shape from being asked what the *type*
/// knows: `{ i1, T }` and a two-field struct are the same `StructValue`, so "is
/// this a nullable" only the type can answer.
///
/// An LLVM integer carries no signedness either: `4000000000` and `-294967296`
/// are the same bits, and only the HIR type says which reading was meant.
#[derive(Clone, Copy)]
pub(super) struct CmpOperand<'ctx, 'a> {
    pub(super) ty: &'a HirType,
    pub(super) value: Value<'ctx>,
}

/// A comparison's two operands.
#[derive(Clone, Copy)]
pub(super) struct Operands<'ctx, 'a> {
    pub(super) lhs: CmpOperand<'ctx, 'a>,
    pub(super) rhs: CmpOperand<'ctx, 'a>,
}

impl<'ctx, 'a> Operands<'ctx, 'a> {
    /// Both operands read as the same type: the nullable payload path, where the
    /// two sides share the inner type by construction.
    pub(super) fn both(l: Value<'ctx>, r: Value<'ctx>, ty: &'a HirType) -> Self {
        Self {
            lhs: CmpOperand { ty, value: l },
            rhs: CmpOperand { ty, value: r },
        }
    }
}

/// What a comparison is, apart from its operands: the operator, the sema-stamped
/// common operand type (never re-running the promotion rule), and the stamp
/// picking the signed vs unsigned integer order predicate.
#[derive(Clone, Copy)]
pub(super) struct CmpSpec<'a> {
    pub(super) op: CmpOp,
    pub(super) common_ty: &'a HirType,
    pub(super) signedness: ScalarSignedness,
}

/// Lowers a comparison to an `i1`.
pub(in crate::hir_codegen) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirCmpBinary,
) -> Result<Value<'ctx>, CodegenError> {
    let spec = CmpSpec {
        op: b.op,
        common_ty: &b.unified_ty,
        signedness: b.signedness,
    };
    let l_raw = cg.lower_expr(&b.lhs)?;
    let r_raw = cg.lower_expr(&b.rhs)?;
    let operands = Operands {
        lhs: CmpOperand {
            ty: &b.lhs.ty,
            value: l_raw,
        },
        rhs: CmpOperand {
            ty: &b.rhs.ty,
            value: r_raw,
        },
    };

    // A tagged `Nullable<value-primitive>` operand (`{ i1, T }`): `x == null` is a
    // present-flag test, `x == concrete` folds the flag into the payload compare.
    // Precedes every path below, which assume scalar / pointer operands.
    if let Some(res) = nullable::cmp_nullable(cg, spec, operands)? {
        return Ok(res);
    }

    // `string | null` against a `string`: content compare with a null guard.
    // Precedes the pointer shortcut, which would compare the pointers by identity.
    if let Some(res) = strings::cmp_string_nullable(cg, spec.op, operands)? {
        return Ok(res);
    }

    // Strings compare by content through the stdlib `__stringEquals`. Read off
    // `unified_ty`, so a monomorphised `HashMap<string, V>` key compare, whose
    // operand `body_subst` rewrites to `String`, takes this path too. Precedes
    // the pointer-pair shortcut.
    if matches!(spec.common_ty, HirType::String) {
        return strings::cmp_strings(cg, spec.op, operands);
    }

    // `q == null` and `q1 == q2` compare the pointer pair directly, bypassing
    // numeric coercion.
    if l_raw.as_pointer().is_some() || r_raw.as_pointer().is_some() {
        return cmp_pointers(cg, spec.op, operands);
    }
    value_cmp(cg, spec, operands)
}

/// Compares two plain operands at `spec.common_ty`.
///
/// An enum value materialises in two shapes: a variant literal is the bare tag,
/// a load from an enum-typed slot the single-field `%T.<Enum>` wrapper struct.
/// The comparison consumes the tag, so an enum operand is unwrapped first, as
/// the sema-stamped type says rather than as the value's shape suggests.
///
/// The nullable path calls this on its unwrapped payloads rather than
/// [`scalar_cmp`]: a `Color | null` compared against `Color::Green` must reach
/// the same tag unwrap, or the numeric core receives a struct.
pub(super) fn value_cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spec: CmpSpec<'_>,
    operands: Operands<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    if !read::layout::is_user_enum(cg, spec.common_ty) {
        return scalar_cmp(cg, spec, operands);
    }
    let unwrapped = Operands {
        lhs: CmpOperand {
            value: aggregates::unwrap_enum_tag(cg, operands.lhs.value)?,
            ..operands.lhs
        },
        rhs: CmpOperand {
            value: aggregates::unwrap_enum_tag(cg, operands.rhs.value)?,
            ..operands.rhs
        },
    };
    scalar_cmp(cg, spec, unwrapped)
}

/// The float predicate of `op`. `!=` is unordered (`NaN != x` is true, as in
/// IEEE), since an ordered predicate would make `NaN != NaN` false.
fn float_predicate(op: CmpOp) -> FloatCmp {
    match op {
        CmpOp::Eq => FloatCmp::Eq,
        CmpOp::NotEq => FloatCmp::Ne,
        CmpOp::Less => FloatCmp::Lt,
        CmpOp::LessEq => FloatCmp::Le,
        CmpOp::Greater => FloatCmp::Gt,
        CmpOp::GreaterEq => FloatCmp::Ge,
    }
}

/// The integer predicate of `op`: equality is signedness-invariant, the
/// orderings split into signed and unsigned by the sema stamp.
fn int_predicate(op: CmpOp, signedness: ScalarSignedness) -> IntCmp {
    let order = |rel: OrderRel| {
        if signedness.is_signed() {
            IntCmp::signed(rel)
        } else {
            IntCmp::unsigned(rel)
        }
    };
    match op {
        CmpOp::Eq => IntCmp::Eq,
        CmpOp::NotEq => IntCmp::Ne,
        CmpOp::Less => order(OrderRel::Lt),
        CmpOp::LessEq => order(OrderRel::Le),
        CmpOp::Greater => order(OrderRel::Gt),
        CmpOp::GreaterEq => order(OrderRel::Ge),
    }
}

/// Numeric / char comparison of two known scalars: coerces each side to
/// `spec.common_ty` (the sema-stamped promotion result) and emits the float or
/// integer predicate. Separate so the `Nullable<value-primitive>` payload
/// compare reuses the same rule.
fn scalar_cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spec: CmpSpec<'_>,
    operands: Operands<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let CmpSpec {
        op,
        common_ty,
        signedness,
    } = spec;
    let l = coerce_numeric(cg, operands.lhs.value, operands.lhs.ty, common_ty)?;
    let r = coerce_numeric(cg, operands.rhs.value, operands.rhs.ty, common_ty)?;
    if common_ty.is_float() {
        let cmp_result = cg.ir().float_compare(
            float_predicate(op),
            downcast::expect_float(l, "cmp lhs coerces to float")?,
            downcast::expect_float(r, "cmp rhs coerces to float")?,
            labels::LL_FCMP,
        )?;
        // Float compares accept fast-math flags too.
        if let Some(inst) = cmp_result.as_int().instruction() {
            fast_math::apply_to_instruction(inst, cg.current_fp_mode());
        }
        return Ok(cmp_result.into());
    }
    Ok(cg
        .ir()
        .int_compare(
            int_predicate(op, signedness),
            downcast::expect_int(l, "cmp lhs coerces to int")?,
            downcast::expect_int(r, "cmp rhs coerces to int")?,
            labels::LL_ICMP,
        )?
        .as_int()
        .into())
}

/// `q == null`, `null != q` and `ptr_a == ptr_b`. A mixed pointer / integer pair
/// is compared as `ptrtoint i64` words. Ordering ops are rejected upstream:
/// sema's `is_ordered` accepts only numeric / char / unit.
fn cmp_pointers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    operands: Operands<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let pred = match op {
        CmpOp::Eq => IntCmp::Eq,
        CmpOp::NotEq => IntCmp::Ne,
        // Sema/codegen drift; coercing to `Eq` would mask the upstream bug.
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            return Err(internal_err(msg::CMP_POINTERS_ORDERED_UNSUPPORTED));
        }
    };
    let fb = cg.ir();
    let (l_raw, r_raw) = (operands.lhs.value, operands.rhs.value);
    // Two pointers compare as `icmp ptr` directly.
    if let (Some(lp), Some(rp)) = (l_raw.as_pointer(), r_raw.as_pointer()) {
        return Ok(fb
            .ptr_compare(pred, lp, rp, labels::LL_ICMP)?
            .as_int()
            .into());
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let lhs = WordSource {
        value: l_raw,
        invariant: "cmp_pointers lhs must be int-like",
    };
    let rhs = WordSource {
        value: r_raw,
        invariant: "cmp_pointers rhs must be int-like",
    };
    let li = as_word(&fb, lhs, i64_ty)?;
    let ri = as_word(&fb, rhs, i64_ty)?;
    Ok(fb
        .int_compare(pred, li, ri, labels::LL_ICMP)?
        .as_int()
        .into())
}

/// One side of a pointer comparison, with the refusal that names it.
struct WordSource<'ctx> {
    value: Value<'ctx>,
    invariant: &'static str,
}

/// One side of a pointer comparison as a machine word: a pointer reinterpreted,
/// an integer as it stands.
///
/// The mixed shape reaches here (`q == 0`, the right side typed as an integer by
/// sema); `invariant` names the side so a third kind says which operand was wrong.
fn as_word<'ctx>(
    fb: &FnBuilder<'ctx, '_>,
    source: WordSource<'ctx>,
    word: IntRepr<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    match source.value.as_pointer() {
        Some(p) => Ok(fb.ptr_to_int(p, word, labels::LL_PTR_TO_INT)?),
        None => Ok(downcast::expect_int(source.value, source.invariant)?),
    }
}

#[cfg(test)]
#[path = "cmp_tests.rs"]
mod tests;
