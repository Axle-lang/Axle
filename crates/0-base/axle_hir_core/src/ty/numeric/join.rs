//! The type two numeric values meet at.
//!
//! Two questions, kept apart because they refuse different pairs. The branches of
//! a `?:` or a `match` meet where **no value is lost**
//! ([`HirType::join_lossless`]); the operands of an operator meet at the **wider**
//! of the two ([`HirType::join_numeric`]), where `i64 + f32` is an `f32`. A signed
//! integer beside an unsigned one loses nothing when it is the wider, so branches
//! may meet there; an operator refuses the mix whatever the widths.

use axle_common::IntBits;

use crate::ty::{Conversion, HirType};

/// The verdict on joining two numeric operands into one result type.
///
/// "There is no join" hides two situations a caller must report differently. A
/// `string * 2` is an error about what the operands *are*; a `u32 + i32` is two
/// perfectly good integers whose join would have to invent a reading of the bits.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum NumericJoin {
    /// The promoted type both operands coerce to.
    Ok(HirType),
    /// Both are integers, and one is signed while the other is not.
    SignednessMismatch,
    /// At least one side is not numeric, or two vector shapes disagree.
    NotNumeric,
}

/// Where a numeric type stands in the widening order. The order of the variants is
/// the order of the types: any float is wider than any integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NumericRank {
    Byte,
    Half,
    Word,
    Double,
    Float32,
    Float64,
}

impl HirType {
    /// The type two branches of a ternary or a `match` both reach without loss, or
    /// `None` when neither reaches the other.
    ///
    /// The wider of the pair under [`HirType::conversion`], not the first branch's
    /// type: `c ? 1 : x` with `x : i64` is an `i64`, and `i32` against `u32` has no
    /// join, the same refusal a `let` gives.
    pub fn join_lossless(&self, other: &HirType) -> Option<HirType> {
        if self == other {
            return Some(self.clone());
        }
        if !(self.is_numeric() && other.is_numeric()) {
            return None;
        }
        match (self.conversion(other), other.conversion(self)) {
            (Conversion::Lossless, _) => Some(other.clone()),
            (_, Conversion::Lossless) => Some(self.clone()),
            _ => None,
        }
    }

    /// Join two operand types, naming a signedness mix as its own verdict.
    ///
    /// `i32` and `u32` are equally wide, so a join by width has no reason to prefer
    /// either, and whichever it picked would decide whether `-1 < 1` is true. The
    /// cast the user writes instead says which reading they meant.
    ///
    /// The rule is about two integers: `u32 + f64` is an `f64`, as `i32 + f64` is.
    pub fn join_numeric(&self, other: &HirType) -> NumericJoin {
        if let (Some(left), Some(right)) = (self.int_kind(), other.int_kind()) {
            if left.is_signed() != right.is_signed() {
                return NumericJoin::SignednessMismatch;
            }
        }
        match self.promote_numeric(other) {
            Some(joined) => NumericJoin::Ok(joined),
            None => NumericJoin::NotNumeric,
        }
    }

    /// The wider of two numeric types, `self` on a tie, `None` when either is not
    /// numeric.
    ///
    /// Two vectors keep their shape: they join only when they agree on the lane type
    /// and the lane count, and a scalar is never broadcast.
    ///
    /// Blind to signedness, since `i32` and `u32` tie. A caller that types an
    /// expression the user wrote asks [`HirType::join_numeric`] and reports the mix.
    pub fn promote_numeric(&self, other: &HirType) -> Option<HirType> {
        if let (HirType::Vec { .. }, HirType::Vec { .. }) = (self, other) {
            return (self == other).then(|| self.clone());
        }
        let (rank, other_rank) = (self.numeric_rank()?, other.numeric_rank()?);
        Some(match rank >= other_rank {
            true => self.clone(),
            false => other.clone(),
        })
    }

    /// An integer ranks by its width alone, read off [`HirType::int_kind`] so a type
    /// classified there is ranked here.
    fn numeric_rank(&self) -> Option<NumericRank> {
        if let Some(kind) = self.int_kind() {
            return Some(match kind.width() {
                IntBits::B8 => NumericRank::Byte,
                IntBits::B16 => NumericRank::Half,
                IntBits::B32 => NumericRank::Word,
                IntBits::B64 => NumericRank::Double,
            });
        }
        if matches!(self, HirType::F32) {
            return Some(NumericRank::Float32);
        }
        if matches!(self, HirType::F64) {
            return Some(NumericRank::Float64);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HirType::*;

    fn vector(elem: HirType, lanes: u32) -> HirType {
        Vec {
            elem: Box::new(elem),
            lanes,
        }
    }

    #[test]
    fn test_promote_numeric_takes_the_wider_side() {
        assert_eq!(I8.promote_numeric(&I64), Some(I64));
        assert_eq!(I32.promote_numeric(&I16), Some(I32));
        assert_eq!(F32.promote_numeric(&F64), Some(F64));
    }

    #[test]
    fn test_promote_numeric_any_float_is_wider_than_any_integer() {
        assert_eq!(I32.promote_numeric(&F32), Some(F32));
        assert_eq!(F64.promote_numeric(&I64), Some(F64));
        assert_eq!(U64.promote_numeric(&F32), Some(F32));
    }

    #[test]
    fn test_promote_numeric_non_numeric_side_is_none() {
        assert_eq!(Bool.promote_numeric(&I32), None);
        assert_eq!(I32.promote_numeric(&String), None);
    }

    /// The left type wins a tie, so `x op x` keeps the type of `x`.
    #[test]
    fn test_promote_numeric_tie_keeps_the_left_type() {
        assert_eq!(I32.promote_numeric(&I32), Some(I32));
        assert_eq!(I32.promote_numeric(&U32), Some(I32));
        assert_eq!(U32.promote_numeric(&I32), Some(U32));
    }

    #[test]
    fn test_promote_numeric_vectors_join_only_on_the_same_shape() {
        let lanes = vector(I32, 4);
        assert_eq!(lanes.promote_numeric(&lanes), Some(lanes.clone()));
        for other in [vector(I32, 8), vector(U32, 4), I32] {
            assert_eq!(lanes.promote_numeric(&other), None, "{other:?}");
            assert_eq!(other.promote_numeric(&lanes), None, "{other:?}");
        }
    }

    #[test]
    fn test_join_numeric_names_a_signedness_mix_apart_from_a_non_number() {
        assert_eq!(I32.join_numeric(&U32), NumericJoin::SignednessMismatch);
        assert_eq!(I64.join_numeric(&U8), NumericJoin::SignednessMismatch);
        assert_eq!(U32.join_numeric(&F64), NumericJoin::Ok(F64));
        assert_eq!(I32.join_numeric(&String), NumericJoin::NotNumeric);
    }

    #[test]
    fn test_join_lossless_picks_the_type_both_sides_widen_to() {
        assert_eq!(I32.join_lossless(&I64), Some(I64));
        assert_eq!(I64.join_lossless(&I32), Some(I64));
        assert_eq!(U8.join_lossless(&I16), Some(I16));
        assert_eq!(I32.join_lossless(&U32), None);
        assert_eq!(Bool.join_lossless(&I32), None);
        assert_eq!(Bool.join_lossless(&Bool), Some(Bool));
    }

    /// Where the two joins part: an operator accepts the rounding, a branch does not.
    #[test]
    fn test_join_lossless_refuses_the_rounding_an_operator_accepts() {
        assert_eq!(I64.promote_numeric(&F32), Some(F32));
        assert_eq!(I64.join_lossless(&F32), None);
    }
}
