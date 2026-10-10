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
    // A tagged `Nullable<value-primitive>` operand (a `{ i1, T }` struct): `x ==
    // null` is a present-flag test, and `x == concrete` folds the flag into the
    // payload compare. Must precede every path below, which assume scalar /
    // pointer operands.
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
    // String comparison is by content, not pointer identity: route to the stdlib
    // `__stringEquals`. Read off the sema-stamped `unified_ty` — a monomorphised
    // `HashMap<string, V>` key compare has `body_subst` rewrite the operand to
    // `String`, so this fires there too. Must precede the pointer-pair shortcut.
    if matches!(unified_ty, HirType::String) {
        return strings::cmp_strings(cg, op, l_raw, r_raw);
    }
    // Pointer / null comparison: bypass the numeric coercion path and emit
    // `icmp eq/ne` straight on the pointer pair. Reached by `q == null` and
    // `q1 == q2` once sema's strict null discipline let them through.
    if l_raw.as_pointer().is_some() || r_raw.as_pointer().is_some() {
        return cmp_pointers(cg, op, l_raw, r_raw);
    }
    value_cmp(
        cg,
        op,
        Operands::new(l_raw, r_raw, lhs, rhs),
        unified_ty,
        signedness,
    )
}

/// A comparison's two operands: the values already lowered, and the HIR types
/// they came from.
///
/// The types travel with the values because the coercion needs them — an LLVM
/// integer carries no signedness, so `4000000000` and `-294967296` are the same
/// bits and only the HIR type says which reading was meant. Grouped rather than
/// passed as a fourth and fifth positional, which is also what keeps a
/// comparison's own typing out of the argument list (CONV-014).
pub(super) struct Operands<'ctx, 'a> {
    l: Value<'ctx>,
    r: Value<'ctx>,
    l_ty: &'a HirType,
    r_ty: &'a HirType,
}

impl<'ctx, 'a> Operands<'ctx, 'a> {
    pub(super) fn new(
        l: Value<'ctx>,
        r: Value<'ctx>,
        l_expr: &'a HirExpr,
        r_expr: &'a HirExpr,
    ) -> Self {
        Self {
            l,
            r,
            l_ty: &l_expr.ty,
            r_ty: &r_expr.ty,
        }
    }

    /// Both operands read as the same type — the nullable payload path, where
    /// the two sides are the same inner type by construction.
    pub(super) fn both(l: Value<'ctx>, r: Value<'ctx>, ty: &'a HirType) -> Self {
        Self {
            l,
            r,
            l_ty: ty,
            r_ty: ty,
        }
    }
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
    operands: Operands<'ctx, '_>,
    common_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let Operands { l, r, l_ty, r_ty } = operands;
    let (l, r) = if aggregates::is_user_enum(cg, common_ty) {
        (
            aggregates::unwrap_enum_tag(cg, l)?,
            aggregates::unwrap_enum_tag(cg, r)?,
        )
    } else {
        (l, r)
    };
    scalar_cmp(cg, op, Operands { l, r, l_ty, r_ty }, common_ty, signedness)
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
    operands: Operands<'ctx, '_>,
    common_ty: &HirType,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let Operands { l, r, l_ty, r_ty } = operands;
    let l = coerce_numeric(cg, l, l_ty, common_ty)?;
    let r = coerce_numeric(cg, r, r_ty, common_ty)?;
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
            fast_math::apply_to_instruction(inst, cg.current_fp_mode());
        }
        Ok(cmp_result.into())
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
        // Ordering on pointers is rejected by sema (`is_ordered` accepts only
        // numeric / char / unit), so this arm is a sema/codegen drift; fail loud
        // rather than coerce to `EQ`, which would mask the upstream bug.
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
