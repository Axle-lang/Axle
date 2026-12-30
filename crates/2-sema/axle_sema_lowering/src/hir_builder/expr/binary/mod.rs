//! Binary operators: the routing table (`dispatch`) and the thematic
//! checkers it routes to — arith / bit / cmp / logic / range, plus the shift
//! count's own window (`shift_count`).

use axle_diagnostics::Span;
use axle_hir_core::ty::{HirType, NumericJoin};

use axle_hir::expr::HirExpr;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::literals;

pub mod arith;
pub mod bit;
pub mod bit_vector;
pub mod cmp;
pub mod dispatch;
pub mod logic;
pub mod range;
pub mod shift_count;
pub mod structural;

/// Give a bare integer literal written against an unsigned operand that
/// operand's type, when the value fits it.
///
/// A literal has no type of its own — `255` is whatever the context needs —
/// and Axle already says so at a `let` (`let x : u8 = 255` types the literal
/// `u8`). A binary operator is the same context: `a != 255` on a `u8` means
/// the `u8` 255, and without this it means the `i32` 255 and the operator sees
/// a signedness mix it must refuse. The refusal would be correct about the
/// types and wrong about the program, and it would make the unsigned types
/// unusable — every comparison against a constant would need a cast.
///
/// **Only an unsigned counterpart pulls the literal in**, and that asymmetry
/// is deliberate rather than incidental. Against a signed operand the existing
/// rule already accepts the literal by promoting both to the wider type, so
/// there is nothing here to fix — and adopting would *change what a program
/// computes*: `a + 100` on an `i8` promotes to `i32` and yields 200,
/// where typing the literal `i8` would wrap it to -56. A rule that makes
/// unsigned usable must not silently re-answer signed arithmetic.
///
/// A negative literal is not a bare literal — the parser builds `-1` as
/// `Unary(Neg, 1)` — so it never reaches here, and `c > -1` on an unsigned `c`
/// stays the mix it is.
pub(crate) fn adopt_unsigned_literal_type(lhs: &mut HirExpr, rhs: &mut HirExpr) {
    adopt_against_unsigned(lhs, &rhs.ty);
    adopt_against_unsigned(rhs, &lhs.ty);
}

/// Give a literal shifted by a variable the type it meets the other operand at,
/// so `flags | (1 << n)` over an `i64` shifts in 64 bits.
///
/// That type is the promoted one: beside a narrow signed value it is `i32`, as it
/// is for a bare literal. An unsigned value gives its own type, which is the only
/// one the two can meet at.
pub(crate) fn adopt_shifted_literal_width(lhs: &mut HirExpr, rhs: &mut HirExpr) {
    adopt_shift_beside(lhs, &rhs.ty);
    adopt_shift_beside(rhs, &lhs.ty);
}

fn adopt_shift_beside(shifted: &mut HirExpr, other: &HirType) {
    let other = other.peel_nullable();
    match shifted.ty.join_numeric(other) {
        NumericJoin::Ok(joined) => shifted.adopt_shifted_width(&joined),
        NumericJoin::SignednessMismatch => shifted.adopt_shifted_width(other),
        NumericJoin::NotNumeric => false,
    };
}

fn adopt_against_unsigned(lit: &mut HirExpr, other: &HirType) {
    // Peeled here too, so the signedness read is of the value being compared
    // and not of the `T | null` wrapper, whose `scalar_signedness` is the
    // inert default.
    if other.peel_nullable().scalar_signedness().is_signed() {
        return;
    }
    literals::adopt_literal_type(lit, other);
}

/// Give a float constant written against an `f32` operand the operand's width.
///
/// A float literal has no width of its own, and an `f32` beside it is the
/// context that says which: `a * 0.5` on an `f32` is `f32` arithmetic. Without
/// this the literal is an `f64`, the join widens the whole operation to `f64`,
/// and every `f32` line needs `0.5 as f32` to stay `f32`.
///
/// Unlike the integer rule above, there is no promotion to re-answer: an
/// `f32` meeting an `f64` literal only ever widened to `f64`, which an `f32`
/// slot then refused. Only a constant adopts (`HirExpr::adopt_float_width`); a
/// typed `f64` value beside an `f32` stays the mismatch it is.
pub(crate) fn adopt_float_literal_width(lhs: &mut HirExpr, rhs: &mut HirExpr) {
    if lhs.ty.peel_nullable() == &HirType::F32 {
        rhs.adopt_float_width(&HirType::F32);
    }
    if rhs.ty.peel_nullable() == &HirType::F32 {
        lhs.adopt_float_width(&HirType::F32);
    }
}

/// Give a literal written against a comparison's other operand that operand's
/// type, whenever doing so cannot change the answer.
///
/// The arithmetic rule above refuses a signed counterpart because `a + 100` on
/// an `i8` is computed in `i32`, so typing the literal `i8` would re-answer it.
/// A comparison folds nothing into a wider result: `a < 100` is the same truth
/// in `i8` as in `i32` once the value fits, and a literal beside an `f32` that
/// the `f32` holds exactly is the same truth in `f32` as in `f64`. A literal
/// the type cannot hold exactly stays as written and keeps its promotion.
///
/// Without it every narrow or single-precision lane meets a literal of another
/// type, so the comparison runs widened and a vector select over it is refused
/// as mixing lanes.
pub(crate) fn adopt_comparison_literal_types(lhs: &mut HirExpr, rhs: &mut HirExpr) {
    adopt_shifted_literal_width(lhs, rhs);
    literals::adopt_literal_type(lhs, &rhs.ty);
    literals::adopt_literal_type(rhs, &lhs.ty);
    literals::adopt_exact_float_literal_width(lhs, &rhs.ty);
    literals::adopt_exact_float_literal_width(rhs, &lhs.ty);
}

/// Every literal adoption for two values that meet at one type — the operands
/// of an operator, the branches of a ternary, a pair of match arms — so every
/// door that joins two values lets a bare constant take the typed side's width
/// the same way.
pub(crate) fn adopt_literal_widths(lhs: &mut HirExpr, rhs: &mut HirExpr) {
    adopt_shifted_literal_width(lhs, rhs);
    adopt_unsigned_literal_type(lhs, rhs);
    adopt_float_literal_width(lhs, rhs);
}

/// Report a signed/unsigned mix on a binary operator, naming the signed side
/// first whichever order the user wrote the operands in.
///
/// Shared by the three operators that join their operands (`arith`, `bit`,
/// `cmp`) so the wording and the argument order have one home: the hint offers
/// both casts by name, and a site that guessed which side was which would
/// offer `… as u32` for the operand that already is one.
pub(crate) fn report_signedness_mix(ctx: &mut LowerCtx, lhs: &HirType, rhs: &HirType, span: Span) {
    let (signed, unsigned) = if lhs.scalar_signedness().is_signed() {
        (lhs, rhs)
    } else {
        (rhs, lhs)
    };
    let (signed, unsigned) = (ctx.pretty_type(signed), ctx.pretty_type(unsigned));
    ctx.err(SemanticError::signed_unsigned_mix(&signed, &unsigned, span));
}
