//! Comparison op lowering: the `cmp` dispatcher, the numeric
//! `scalar_cmp` core, and the dedicated pointer-pair `cmp_pointers`
//! path. The nullable-operand and string-content comparisons live in
//! the `nullable` / `strings` submodules.

mod nullable;
pub(in crate::hir_codegen) mod strings;

use axle_common::IntBits;
use axle_hir::{CmpOp, HirExpr, HirType, ScalarSignedness};

use axle_codegen_kernel::compare::{FloatCmp, IntCmp, OrderRel};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{FnBuilder, Int, Value};
use axle_codegen_kernel::types::IntRepr;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::numeric::coerce_numeric;
use crate::hir_codegen::optimization::fast_math;
use crate::hir_codegen::{aggregates, ProgramCodegen};
use crate::labels;

/// One side of a comparison: the sema-stamped type of the operand, and
/// the value it lowered to.
///
/// The two travel together everywhere below, and separating them is how
/// a lowering reads one operand's type against the other's value — a
/// mistake nothing would catch, since both sides have the same Rust
/// types. Pairing them also stops the shape of the *value* from being
/// asked what the *type* knows: `{ i1, T }` and a two-field struct are
/// the same `StructValue`, so "is this a nullable" is a question only
/// the type can answer.
#[derive(Clone, Copy)]
pub(super) struct CmpOperand<'ctx, 'a> {
    pub(super) ty: &'a HirType,
    pub(super) value: Value<'ctx>,
}

/// Lower a comparison. Always yields an `i1` (bool).
///
/// `unified_ty` is the sema-stamped common operand type — codegen
/// reads it directly instead of re-running the promotion rule.
/// `signedness` is the sema stamp picking the `S*` vs `U*` integer
/// order predicate (every current scalar is signed).
pub(in crate::hir_codegen) fn cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr,
    rhs: &HirExpr,
    unified_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let l_raw = cg.lower_expr(lhs)?;
    let r_raw = cg.lower_expr(rhs)?;
    // A tagged `Nullable<value-primitive>` operand (a `{ i1, T }` struct)
    // on either side: `x == null` is a present-flag test, and
    // `x == concrete` folds the present flag into the payload compare —
    // `null` is unequal to every concrete value. Must precede every path
    // below, which all assume scalar / pointer operands and would
    // mis-handle the struct.
    let l = CmpOperand {
        ty: &lhs.ty,
        value: l_raw,
    };
    let r = CmpOperand {
        ty: &rhs.ty,
        value: r_raw,
    };
    if let Some(res) = nullable::cmp_nullable(cg, op, l, r, signedness)? {
        return Ok(res);
    }
    // `string | null` against a concrete `string`: content compare with a
    // null guard. Must precede the pointer shortcut, which would compare
    // the two `AxleString` pointers by identity.
    if let Some(res) = strings::cmp_string_nullable(cg, op, lhs, rhs, l_raw, r_raw)? {
        return Ok(res);
    }
    // String comparison is by content, not pointer identity: route to
    // the stdlib `__stringEquals` (the same native `s.equals(t)` uses).
    // Read off the sema-stamped `unified_ty` — for a monomorphised
    // `HashMap<string, V>` key compare, `body_subst` rewrites the
    // generic operand type to `String`, so this fires there too. Must
    // precede the pointer-pair shortcut below, which would otherwise
    // `icmp eq ptr` the two AxleString pointers.
    if matches!(unified_ty, HirType::String) {
        return strings::cmp_strings(cg, op, l_raw, r_raw);
    }
    // Pointer↔pointer / pointer↔null comparison: skip the numeric
    // coercion path entirely (it assumes both operands are int /
    // float) and emit `icmp eq/ne` directly on the pointer pair via
    // `ptrtoint`. Triggered by `q == null` and `q1 == q2` once the
    // strict null discipline let the comparison through sema.
    if l_raw.as_pointer().is_some() || r_raw.as_pointer().is_some() {
        return cmp_pointers(cg, op, l_raw, r_raw);
    }
    value_cmp(cg, op, l_raw, r_raw, unified_ty, signedness)
}

/// Compare two plain operands at `common_ty`.
///
/// An enum value materialises in two shapes: a variant literal is the
/// bare tag, while a load from an enum-typed slot yields the
/// single-field `%T.<Enum>` wrapper struct. The comparison consumes the
/// tag, so an enum operand is unwrapped to it first — read off the
/// sema-stamped type, never re-derived from the value's shape.
///
/// The nullable path calls this on its unwrapped payloads rather than
/// [`scalar_cmp`] directly: a `Color | null` compared against a
/// `Color::Green` has to reach the same tag unwrap the bare comparison
/// does, and routing it around this function is what left it landing in
/// the numeric core with a struct in hand.
pub(super) fn value_cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: Value<'ctx>,
    r_raw: Value<'ctx>,
    common_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let (l_raw, r_raw) = if aggregates::is_user_enum(cg, common_ty) {
        (
            aggregates::unwrap_enum_tag(cg, l_raw)?,
            aggregates::unwrap_enum_tag(cg, r_raw)?,
        )
    } else {
        (l_raw, r_raw)
    };
    scalar_cmp(cg, op, l_raw, r_raw, common_ty, signedness)
}

/// Numeric / char comparison once both operands are known scalars.
/// Coerces each side to `common_ty` (the sema-stamped promotion result)
/// and emits the float or integer predicate. Factored out so the
/// `Nullable<value-primitive>` payload compare reuses the exact same
/// rule on the unwrapped value. `signedness` (the sema stamp) picks the
/// `S*` vs `U*` order predicate on the integer path.
fn scalar_cmp<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: Value<'ctx>,
    r_raw: Value<'ctx>,
    common_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let l = coerce_numeric(cg, l_raw, common_ty)?;
    let r = coerce_numeric(cg, r_raw, common_ty)?;
    if common_ty.is_float() {
        let pred = match op {
            CmpOp::Eq => FloatCmp::Eq,
            // Unordered: `NaN != x` is true (IEEE / Rust semantics).
            // `ONE` (ordered) would wrongly make `NaN != NaN` false.
            CmpOp::NotEq => FloatCmp::Ne,
            CmpOp::Less => FloatCmp::Lt,
            CmpOp::LessEq => FloatCmp::Le,
            CmpOp::Greater => FloatCmp::Gt,
            CmpOp::GreaterEq => FloatCmp::Ge,
        };
        let cmp_result = cg.ir().float_compare(
            pred,
            downcast::expect_float(l, "cmp lhs coerces to float")?,
            downcast::expect_float(r, "cmp rhs coerces to float")?,
            labels::LL_FCMP,
        )?;
        // Float compares accept fast-math flags too; stamp via the
        // underlying instruction.
        if let Some(inst) = cmp_result.as_int().instruction() {
            fast_math::apply_to_instruction(inst, cg.state.bindings.current_fp_mode);
        }
        Ok(cmp_result.as_int().into())
    } else {
        // Equality is signedness-invariant; the ordering predicates split
        // signed (`S*`) vs unsigned (`U*`) per the sema stamp. Every
        // current scalar is signed, so the `S*` arm is taken today.
        let pred = match (op, signedness.is_signed()) {
            (CmpOp::Eq, _) => IntCmp::Eq,
            (CmpOp::NotEq, _) => IntCmp::Ne,
            (CmpOp::Less, true) => IntCmp::signed(OrderRel::Lt),
            (CmpOp::Less, false) => IntCmp::unsigned(OrderRel::Lt),
            (CmpOp::LessEq, true) => IntCmp::signed(OrderRel::Le),
            (CmpOp::LessEq, false) => IntCmp::unsigned(OrderRel::Le),
            (CmpOp::Greater, true) => IntCmp::signed(OrderRel::Gt),
            (CmpOp::Greater, false) => IntCmp::unsigned(OrderRel::Gt),
            (CmpOp::GreaterEq, true) => IntCmp::signed(OrderRel::Ge),
            (CmpOp::GreaterEq, false) => IntCmp::unsigned(OrderRel::Ge),
        };
        Ok(cg
            .ir()
            .int_compare(
                pred,
                downcast::expect_int(l, "cmp lhs coerces to int")?,
                downcast::expect_int(r, "cmp rhs coerces to int")?,
                labels::LL_ICMP,
            )?
            .as_int()
            .into())
    }
}

/// Pointer comparison helper. `q == null`, `null != q`, and
/// `ptr_a == ptr_b` all route through here. We `ptrtoint i64` both
/// sides (well-defined under LLVM's pointer↔int rules for opaque
/// pointers) and emit a regular `icmp eq/ne`. Ordering ops are
/// rejected upstream — sema's `is_ordered` only accepts numeric /
/// char / unit, so a `<` between pointers can't reach this site.
fn cmp_pointers<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    l_raw: Value<'ctx>,
    r_raw: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let pred = match op {
        CmpOp::Eq => IntCmp::Eq,
        CmpOp::NotEq => IntCmp::Ne,
        // Ordering on pointers is rejected by sema (`is_ordered`
        // only accepts numeric / char / unit). Reaching this arm
        // therefore signals a sema/codegen drift, and we fail loud
        // with `Internal` rather than silently coerce to `EQ` —
        // coercing would mask the upstream bug as a
        // wrong-but-not-crashing comparison.
        CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => {
            return Err(internal_err(msg::CMP_POINTERS_ORDERED_UNSUPPORTED));
        }
    };
    let fb = cg.ir();
    // Fast path: when both operands are pointers, LLVM accepts `icmp eq ptr`
    // directly — no need to detour through ptrtoint + int icmp. Saves two
    // instructions per pointer comparison.
    if let (Some(lp), Some(rp)) = (l_raw.as_pointer(), r_raw.as_pointer()) {
        return Ok(fb
            .ptr_compare(pred, lp, rp, labels::LL_ICMP)?
            .as_int()
            .into());
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let li = as_word(&fb, l_raw, i64_ty, "cmp_pointers lhs must be int-like")?;
    let ri = as_word(&fb, r_raw, i64_ty, "cmp_pointers rhs must be int-like")?;
    Ok(fb
        .int_compare(pred, li, ri, labels::LL_ICMP)?
        .as_int()
        .into())
}

/// One side of a pointer comparison as a machine word: a pointer reinterpreted,
/// an integer as it stands.
///
/// The mixed shape is what reaches here — a `q == 0` whose right side sema
/// typed as an integer — and `invariant` names the side, so a third kind is a
/// refusal that says which operand was wrong.
fn as_word<'ctx>(
    fb: &FnBuilder<'ctx, '_>,
    v: Value<'ctx>,
    word: IntRepr<'ctx>,
    invariant: &'static str,
) -> Result<Int<'ctx>, CodegenError> {
    match v.as_pointer() {
        Some(p) => Ok(fb.ptr_to_int(p, word, labels::LL_PTR_TO_INT)?),
        None => Ok(downcast::expect_int(v, invariant)?),
    }
}
