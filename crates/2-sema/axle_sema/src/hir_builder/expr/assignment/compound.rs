//! `x op= v` — the read-modify-write assignments, and the short-circuit ones
//! that cannot be.
//!
//! The arithmetic (`+=`, `-=`, `*=`, `/=`, `%=`) and bitwise (`|=`, `&=`,
//! `^=`, `<<=`, `>>=`) families share the [`HirCompoundExpr`] variant so
//! codegen evaluates the target's index / field path exactly once.
//!
//! The short-circuit family (`&&=`, `||=`, `??=`) cannot ride it — a
//! read-modify-write always evaluates its right-hand side — so it desugars to
//! `Assign(target, target OP value)` and is gated to side-effect-free targets.
//!
//! Split from [`super`], which owns the plain `=` and the increments: what is
//! here is the family whose right-hand side is *combined* with the slot's own
//! value rather than stored into it, and that is what every rule below turns
//! on.

use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, BitOp, CompoundOp, HirAssignExpr, HirCompoundExpr, HirExpr, HirExprKind, HirLValue,
    HirType, LogicOp, OverflowSafety, PlaceRef,
};

use super::bounded_slot;
use super::classify::{classify_arith, classify_bit, classify_logical, LogicalCompound};
use super::narrowing::{
    invalidate_narrowing, invalidate_null_narrowing, invalidate_type_narrowing,
};
use super::{check_assignable, lvalue_type};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::binary::arith;
use crate::hir_builder::expr::binary::bit_vector::{self, VectorBitOperands};
use crate::hir_builder::expr::binary::shift_count;
use crate::hir_builder::expr::coerce::{into_slot, string_concat};
use crate::hir_builder::expr::{check_null_coalesce, convert_expression, logic_binary, lvalue};

/// The scalar compound bitwise gate, mirroring the stand-alone operator's
/// (`binary::bit::check`): both the target and the RHS must be integer. A
/// float / bool compound bit (`f &= g`, `b ^= c`) is rejected with the same
/// E0001 so codegen's `apply_bit_op` (which assumes integer operands) is never
/// reached on a non-integer one.
///
/// Already-errored subtrees (`Unit` / `Error`) pass through without a duplicate
/// diagnostic.
///
/// A shift count is not assigned into the slot — `x >>= n` shifts by `n`, it
/// does not store it — so it is exempt from the assignability gate exactly as
/// `x >> n` is exempt from the join. Without the exemption `c >>= 1` on a `u32`
/// reports "cannot assign i32 to a slot of type u32", about a value that never
/// reaches the slot. `& | ^` do combine with the slot's value, so they keep it.
fn gate_scalar_bit_compound(
    ctx: &mut LowerCtx,
    bit: BitOp,
    ty: &HirType,
    rhs: &HirExpr,
    span: Span,
) {
    if !(ty.is_integer() || ty.is_deferred()) || !(rhs.ty.is_integer() || rhs.ty.is_deferred()) {
        let target_type = ctx.pretty_type(ty);
        let value_type = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::bitwise_non_integer(
            &target_type,
            &value_type,
            span,
        ));
    }
    if !bit.is_shift() {
        check_assignable(ctx, &rhs.ty, ty, span);
    }
}

pub(crate) fn lower(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    op: &AstBinaryOp,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);

    // A bounded slot is held to its window by the plain store, so the
    // read-modify-write is written as one.
    let site = bounded_slot::CompoundSite {
        target,
        op,
        value,
        span,
    };
    if let Some(lowered) = bounded_slot::lower_compound(ctx, &lv, &site) {
        return lowered;
    }

    // `x += 1` on a `u32` means the `u32` 1: the right-hand side flows into
    // the slot exactly as a plain assignment's does. Without the slot's type
    // a bare literal took its own default `i32` and the gate below reported
    // "cannot assign i32 to a slot of type u32" about a value that fits.
    let slot = compound_slot_type(ctx, &lv, op);
    let rhs = into_slot::lower_into_slot(ctx, value, slot.as_ref(), into_slot::SlotKind::Place);

    // Upstream already diagnosed an invalid target. Its type maps to
    // `Unit`, which the arith / bit assignability gates below would
    // misread as a mismatch and report a spurious second diagnostic.
    if matches!(lv, HirLValue::Error) {
        return ctx.make_error(span, HirType::Unit);
    }

    if let Some(arith) = classify_arith(op) {
        // Same target-type rule as plain `assign` — `x += y`
        // reports `x`'s type, not `y`'s.
        let ty = lvalue_type(ctx, &lv);
        if arith == ArithOp::Add && matches!(ty, HirType::String) {
            return string_append(ctx, lv, target, rhs, span);
        }
        // The slot is updated in place by one arithmetic instruction, which
        // exists for a number and a SIMD vector only: a struct or a class has
        // no `+=`.
        if !(ty.is_numeric() || ty.is_deferred() || matches!(ty, HirType::Vec { .. })) {
            let target_type = ctx.pretty_type(&ty);
            ctx.err(SemanticError::arith_compound_non_numeric(
                &target_type,
                span,
            ));
            return ctx.make_error(span, HirType::Unit);
        }
        // Mirror `assign`'s assignability gate so e.g. `x += 1.5` where `x : i32`
        // is rejected.
        check_assignable(ctx, &rhs.ty, &ty, span);
        arith::reject_zero_divisor(ctx, arith, &ty, &rhs, span);
        invalidate_narrowing(ctx, &lv, Some(&rhs));
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(arith),
                target: lv,
                value: Box::new(rhs),
                exactness: OverflowSafety::default(),
            }),
        );
    }

    if let Some(bit) = classify_bit(op) {
        // Bitwise compound (`x |= v`, `x &= v`, …): emit a real `Compound`
        // variant rather than desugaring to `Assign(BitBinary(read(target),
        // rhs))` — the desugar form re-evaluates any side-effecting target
        // subexpression (`arr[f()] |= 1` would call `f()` twice, once for the
        // read, once for the write).
        let ty = lvalue_type(ctx, &lv);

        // `x <<= n` shifts by the same count `x = x << n` does, confined to
        // the slot's width by the one rule both spellings read.
        let rhs = if bit.is_shift() {
            shift_count::confine(ctx, &ty, rhs, span)
        } else {
            rhs
        };

        // The vector rule is the stand-alone operator's, against the slot's
        // shape; it already broadcast a scalar count, so the scalar gate has
        // nothing left to say about a vector compound.
        let rhs = match bit_vector::check_operands(ctx, bit, &ty, rhs, span) {
            VectorBitOperands::Scalar(rhs) => {
                gate_scalar_bit_compound(ctx, bit, &ty, &rhs, span);
                rhs
            }
            VectorBitOperands::Accepted(rhs) | VectorBitOperands::Rejected(rhs) => rhs,
        };
        invalidate_narrowing(ctx, &lv, Some(&rhs));
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Bit(bit),
                target: lv,
                value: Box::new(rhs),
                exactness: OverflowSafety::default(),
            }),
        );
    }

    if let Some(logical) = classify_logical(op) {
        return logical_compound(ctx, lv, logical, target, value, span);
    }

    // An operator the three `classify_*` tables don't recognise is a parser↔sema
    // drift: `compound_to_binary_op` only ever produces operators those tables
    // cover. Diagnose the desync rather than returning a mute `HirExpr::Error`
    // that would swallow the fault and surface as an unexplained cascade.
    ctx.err(SemanticError::invalid_compound_operator(span));
    ctx.make_error(span, HirType::Unit)
}

/// The slot type a compound's right-hand side is lowered against, or `None`
/// when it is not a value the slot holds.
///
/// A **shift** count answers `None` for the reason
/// [`gate_scalar_bit_compound`] exempts it from the assignability gate: it is
/// shifted by, not stored. A **logical** compound answers `None` because
/// [`logical_compound`] re-lowers its right-hand side itself.
fn compound_slot_type(ctx: &LowerCtx, lv: &HirLValue, op: &AstBinaryOp) -> Option<HirType> {
    if matches!(lv, HirLValue::Error) {
        return None;
    }
    match (classify_arith(op), classify_bit(op)) {
        (_, Some(bit)) if bit.is_shift() => None,
        (None, None) => None,
        _ => Some(lvalue_type(ctx, lv)),
    }
}

/// `a &&= b` / `a ||= b` / `a ??= b` — short-circuit compounds.
///
/// Unlike the arith / bit families these cannot ride [`HirCompoundExpr`]: a
/// read-modify-write always evaluates the RHS, but the whole point of the
/// logical forms is that `b` runs only when the assignment actually happens.
/// The lowering reuses the canonical short-circuit binaries instead — `a = a &&
/// b` shape — with the target read converted independently of the write lvalue.
///
/// Reading the target twice (once as the binary's LHS, once as the
/// assignment address) is sound only when the target has no
/// side-effecting subexpression, so the form is gated to plain
/// variables and field chains; an `Index` / `Deref` target (whose
/// receiver or index could call) is rejected with a typed hint.
fn logical_compound(
    ctx: &mut LowerCtx,
    lv: HirLValue,
    op: LogicalCompound,
    target: &AstExpression,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    // `lv` is guaranteed non-`Error` here: `lower` short-circuits on
    // `HirLValue::Error` before routing into this path, so no second
    // diagnostic can stack on an already-diagnosed target.
    let ty = lvalue_type(ctx, &lv);
    if !lvalue_is_pure(&lv) {
        ctx.err(SemanticError::logical_compound_target_impure(span));
        return ctx.make_error(span, HirType::Unit);
    }

    // Pure target ⇒ re-converting the AST read is observationally a single
    // evaluation. The canonical binary checkers own the typing rules (bool
    // operands for `&&` / `||`, nullable peel for `??`) and produce the
    // short-circuiting HIR shape codegen already lowers.
    let read = convert_expression(ctx, target);
    let rhs = convert_expression(ctx, value);
    let mut combined = match op {
        LogicalCompound::And => logic_binary::check(ctx, LogicOp::And, read, rhs, span),
        LogicalCompound::Or => logic_binary::check(ctx, LogicOp::Or, read, rhs, span),
        LogicalCompound::Coalesce => check_null_coalesce(ctx, read, rhs, span),
    };

    // The invalidations read the value as the author wrote it; the wrap below
    // only makes it *look* nullable.
    invalidate_null_narrowing(ctx, &lv, &combined);
    invalidate_type_narrowing(ctx, &lv);

    // `??` strips nullability, so for a tagged `{ i1, T }` slot its value is
    // re-wrapped, as a plain assignment's is.
    if matches!(op, LogicalCompound::Coalesce) {
        into_slot::wrap_for_nullable_slot(ctx, &mut combined, &ty);
    }

    check_assignable(ctx, &combined.ty, &ty, span);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Assign(HirAssignExpr {
            target: lv,
            value: Box::new(combined),
        }),
    )
}

/// `s += t` on a `string`: the assignment `s = s + t`, concatenated by the
/// canonical `+` on strings.
///
/// A concatenation builds a new string, so there is no in-place update to
/// lower: the target is read once as the left operand and written once with
/// the result, which is sound only for a target with no side-effecting
/// subexpression — the gate the logical compounds use.
fn string_append(
    ctx: &mut LowerCtx,
    lv: HirLValue,
    target: &AstExpression,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    if !lvalue_is_pure(&lv) {
        ctx.err(SemanticError::logical_compound_target_impure(span));
        return ctx.make_error(span, HirType::Unit);
    }
    let read = convert_expression(ctx, target);
    let combined = string_concat::concat_two(ctx, read, rhs, span);
    invalidate_narrowing(ctx, &lv, Some(&combined));
    ctx.make_expr(
        span,
        HirType::String,
        HirExprKind::Assign(HirAssignExpr {
            target: lv,
            value: Box::new(combined),
        }),
    )
}

/// `true` when re-evaluating the lvalue's read form cannot observe a side
/// effect: a plain binding, or a field chain whose every link is a binding /
/// `self` / another field.
///
/// An `Index` / `Deref` link (or any other expression kind in the chain) may
/// run user code, so the `a = a OP b` desugar would execute it twice.
fn lvalue_is_pure(lv: &HirLValue) -> bool {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) => true,
        HirLValue::Field { receiver, .. } => receiver.as_place().is_some_and(expr_is_pure_chain),
        HirLValue::Index { .. } | HirLValue::Deref(_) | HirLValue::Error => false,
    }
}

fn expr_is_pure_chain(place: PlaceRef) -> bool {
    match place {
        PlaceRef::Local(_) | PlaceRef::Param(_) | PlaceRef::SelfExpr => true,
        PlaceRef::Field(f) => f.receiver.as_place().is_some_and(expr_is_pure_chain),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
    use axle_hir::{ArithOp, BitOp, CompoundOp, HirExpr, HirExprKind, HirFunction, HirLValue};

    use crate::tests::{analyze_code, analyze_code_uninlined};
    use crate::HirProgram;

    /// Every stable diagnostic code the fixture raises; empty when it lowers clean.
    fn codes(source: &str) -> Vec<&'static str> {
        match analyze_code(source) {
            Ok(_) => Vec::new(),
            Err(errors) => errors.iter().map(|e| e.code.stable_id()).collect(),
        }
    }

    /// Counts the expressions of one function body that `matching` accepts.
    struct Count {
        matching: fn(&HirExpr) -> bool,
        hits: usize,
    }

    impl HirVisit for Count {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if (self.matching)(expr) {
                self.hits += 1;
            }
            walk_hir_expr(self, expr);
        }
    }

    fn user_function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .iter_user_functions()
            .find(|f| f.name == name)
            .expect("the fixture declares the function under test")
    }

    fn count_in(program: &HirProgram, name: &str, matching: fn(&HirExpr) -> bool) -> usize {
        let mut count = Count { matching, hits: 0 };
        walk_hir_block(&mut count, &user_function(program, name).body);
        count.hits
    }

    fn is_compound(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Compound(_))
    }

    fn is_assign(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Assign(_))
    }

    fn is_call(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Call(_))
    }

    fn is_index_compound(expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Compound(c) => matches!(c.target, HirLValue::Index { .. }),
            _ => false,
        }
    }

    fn is_sub_compound(expr: &HirExpr) -> bool {
        matches!(&expr.kind, HirExprKind::Compound(c) if c.op == CompoundOp::Arith(ArithOp::Sub))
    }

    fn is_shr_compound(expr: &HirExpr) -> bool {
        matches!(&expr.kind, HirExprKind::Compound(c) if c.op == CompoundOp::Bit(BitOp::Shr))
    }

    #[test]
    fn test_compound_bitwise_on_float_target_refused_e0001() {
        // `f &= g` is refused as the stand-alone `f & g` is, so codegen's
        // integer-only bit lowering never receives a float.
        let source = "fn main() : void { var f : f64 = 6.0; let g : f64 = 3.0; f &= g; }";
        let found = codes(source);
        assert!(
            found.contains(&"E0001"),
            "a float `&=` must be refused with E0001, got {found:?}"
        );
    }

    #[test]
    fn test_compound_arith_wider_rhs_into_narrow_slot_refused_e0001() {
        // `i64` does not narrow into an `i32` slot: the right-hand side flows into
        // the slot under the same width rule a plain assignment applies.
        let source = "fn main() : void { var a : i32 = 1; let b : i64 = 2; a += b; }";
        let found = codes(source);
        assert!(
            found.contains(&"E0001"),
            "`i32 += i64` must be refused with E0001, got {found:?}"
        );
    }

    #[test]
    fn test_compound_bitwise_wider_rhs_into_narrow_slot_refused_e0001() {
        // `|=` combines with the slot's own value, so the RHS is gated against the
        // slot like `+=` is.
        let source = "fn main() : void { var a : i32 = 1; let b : i64 = 2; a |= b; }";
        let found = codes(source);
        assert!(
            found.contains(&"E0001"),
            "`i32 |= i64` must be refused with E0001, got {found:?}"
        );
    }

    #[test]
    fn test_compound_signed_rhs_into_unsigned_slot_refused_e0001() {
        // Implicit widening never crosses signedness, so `i32` into a `u32` slot is
        // refused even though both are four bytes wide.
        let source = "fn main() : void { var u : u32 = 1; let v : i32 = 2; u += v; }";
        let found = codes(source);
        assert!(
            found.contains(&"E0001"),
            "`u32 += i32` must be refused with E0001, got {found:?}"
        );
    }

    #[test]
    fn test_compound_assign_to_immutable_local_refused_e0004() {
        // A compound write goes through the same lvalue door as a plain `=`, so an
        // immutable binding is refused the same way.
        let source = "fn main() : void { let x : i32 = 1; x += 1; }";
        let found = codes(source);
        assert!(
            found.contains(&"E0004"),
            "`x += 1` on an immutable `x` must be refused with E0004, got {found:?}"
        );
    }

    #[test]
    fn test_compound_assign_to_for_of_variable_refused_e0004() {
        // The induction variable of a `for (… of …)` lives in a phi: a compound
        // write to it would be silently lost, so it is refused like a plain write.
        let source = "fn main() : void { for (i of 0..5) { i += 1; } }";
        let found = codes(source);
        assert!(
            found.contains(&"E0004"),
            "`i += 1` on a for-of variable must be refused with E0004, got {found:?}"
        );
    }

    #[test]
    fn test_logical_compound_on_indexed_target_refused_e0001() {
        // `flags[i] ||= true` would evaluate the index twice in the `a = a || b`
        // desugar, so an indexed target is refused.
        let source = "fn main() : void { \
                          let flags : bool[4] = bool[4](false); \
                          let i : i32 = 1; \
                          flags[i] ||= true; \
                      }";
        let found = codes(source);
        assert!(
            found.contains(&"E0001"),
            "`flags[i] ||= true` must be refused with E0001, got {found:?}"
        );
    }

    #[test]
    fn test_compound_array_element_is_one_index_compound() {
        // `a[i] += 2` is one `Compound` whose target is the index place, never an
        // `Assign` that re-spells the place.
        let source = "fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          let i : i32 = 1; \
                          a[i] += 2; \
                      }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_index_compound), 1);
        assert_eq!(count_in(&program, "main", is_assign), 0);
    }

    #[test]
    fn test_compound_side_effecting_index_calls_once() {
        // `a[f()] += 2` must keep one call to `f` in the HIR: the compound form is
        // what lets codegen evaluate the index once.
        let source = "fn f() : i32 { return 1; } \
                      fn main() : void { \
                          var a : i32[4] = i32[4](0); \
                          a[f()] += 2; \
                      }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_compound), 1);
        assert_eq!(count_in(&program, "main", is_call), 1);
    }

    #[test]
    fn test_compound_wider_rhs_into_wider_slot_accepted() {
        // `i32` widens into an `i64` slot under the same rule a plain assignment
        // uses, so the compound is accepted.
        let source = "fn main() : void { var a : i64 = 1; let b : i32 = 2; a += b; }";
        let found = codes(source);
        assert!(
            found.is_empty(),
            "a widening `i64 += i32` must lower clean, got {found:?}"
        );
    }

    #[test]
    fn test_compound_nonzero_literal_divisor_accepted() {
        // Only a zero divisor is refused; `y /= 2` is a legal integer division.
        let source = "fn main() : void { var y : i32 = 10; y /= 2; }";
        let found = codes(source);
        assert!(found.is_empty(), "`y /= 2` must lower clean, got {found:?}");
    }

    #[test]
    fn test_compound_shift_by_literal_on_unsigned_accepted() {
        // The shift count is shifted by, not stored, so a literal `1` is not
        // gated against the `u32` slot.
        let source = "fn main() : void { var c : u32 = 16; c >>= 1; }";
        let found = codes(source);
        assert!(
            found.is_empty(),
            "`c >>= 1` on a `u32` must lower clean, got {found:?}"
        );
    }

    #[test]
    fn test_compound_shift_right_maps_to_shr_variant() {
        // `>>=` must name the arithmetic right shift; a swapped operator would
        // change the sign fill of a negative value.
        let source = "fn main() : void { var c : u32 = 16; c >>= 1; }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_shr_compound), 1);
    }

    #[test]
    fn test_compound_subtract_assign_maps_to_sub_variant() {
        // `-=` must stay a subtraction; mapping it onto `Add` would be silent.
        let source = "fn main() : void { var x : i32 = 5; x -= 1; }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_sub_compound), 1);
    }

    #[test]
    fn test_logical_compound_on_pure_local_desugars_to_assign() {
        // A short-circuit compound must stay an `Assign` around the binary: a
        // `Compound` would evaluate the right-hand side even when it is skipped.
        let source = "fn main() : void { var a : bool = true; let b : bool = false; a &&= b; }";
        let program = analyze_code_uninlined(source);
        assert_eq!(count_in(&program, "main", is_assign), 1);
        assert_eq!(count_in(&program, "main", is_compound), 0);
    }
}
