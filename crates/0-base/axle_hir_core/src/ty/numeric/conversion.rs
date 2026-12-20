//! The numeric conversion matrix: for an ordered pair of types, does every value
//! of the source survive in the target?
//!
//! One table answers for every reader. Assignability reads it to decide which
//! conversions are implicit, the `as` classifier reads it to name the cast it
//! builds, and the checked conversions (`T::from`, `T::exact`, `T::clamp`) read it to
//! tell a conversion that cannot fail from one that can. Two answers to "does
//! `u32` fit `i64`" are two languages.
//!
//! Entry: two resolved types. Exit: a [`Conversion`], total over every pair — a
//! pair that is not numeric on both sides is [`Conversion::Refused`], never a
//! guess.

use axle_common::IntKind;

use crate::ty::HirType;

/// Significand width of an `f32`, in bits: the widest integer it holds exactly.
const F32_SIGNIFICAND_BITS: u32 = 24;

/// Significand width of an `f64`, in bits.
const F64_SIGNIFICAND_BITS: u32 = 53;

/// What converting a value of one numeric type to another does to the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conversion {
    /// Every value of the source is representable in the target, so the
    /// conversion may be implicit: it can neither fail nor round. A `Bounded`
    /// window is not part of the matrix (the pair is read on the base integer
    /// kinds), so a conversion into a windowed type answers by its base and the
    /// window is held where the value is stored.
    Lossless,
    /// Some value of the source is not representable in the target (a narrower
    /// width, a sign the target lacks, a float's fraction, a wider integer than a
    /// significand holds). Only an explicit spelling performs it.
    Narrowing,
    /// The pair is not a numeric conversion at all.
    Refused,
}

impl HirType {
    /// How a value of `self` converts to `to`.
    ///
    /// Identity is [`Conversion::Lossless`]. An integer reaches an integer when
    /// the target's window holds the source's, so `u32 → i64` is lossless and
    /// `i32 → u32` is not; an integer reaches a float when the float's
    /// significand holds every integer of the source, so `i32 → f64` is lossless
    /// and `i32 → f32` is not; a float reaches an integer only by narrowing,
    /// since a fraction, a NaN or an infinity has no integer to be.
    ///
    /// A `Bounded` end is read through to its base integer kind: the matrix
    /// never sees a window, and the store check refuses a value outside it.
    pub fn conversion(&self, to: &HirType) -> Conversion {
        match (self.int_kind(), to.int_kind()) {
            (Some(from), Some(target)) => match from.fits_in(target) {
                true => Conversion::Lossless,
                false => Conversion::Narrowing,
            },
            (Some(from), None) => match to.float_significand_bits() {
                Some(significand) if integer_fits_significand(from, significand) => {
                    Conversion::Lossless
                }
                Some(_) => Conversion::Narrowing,
                None => Conversion::Refused,
            },
            (None, Some(_)) => match self.is_float() {
                true => Conversion::Narrowing,
                false => Conversion::Refused,
            },
            (None, None) => match (self.float_significand_bits(), to.float_significand_bits()) {
                (Some(from), Some(target)) if from <= target => Conversion::Lossless,
                (Some(_), Some(_)) => Conversion::Narrowing,
                (None, _) | (_, None) => Conversion::Refused,
            },
        }
    }

    /// The significand width of a float type, or `None` for any other type.
    fn float_significand_bits(&self) -> Option<u32> {
        if matches!(self, HirType::F32) {
            return Some(F32_SIGNIFICAND_BITS);
        }
        if matches!(self, HirType::F64) {
            return Some(F64_SIGNIFICAND_BITS);
        }
        None
    }
}

/// Whether every integer of `kind` has an exact float with `significand` bits.
///
/// The widest magnitude of a signed `N`-bit integer is the power of two `2^(N-1)`,
/// which one significant bit holds, and its largest value needs `N - 1`; an
/// unsigned one needs all `N`.
fn integer_fits_significand(kind: IntKind, significand: u32) -> bool {
    let needed = match kind.is_signed() {
        true => kind.bits() - 1,
        false => kind.bits(),
    };
    needed <= significand
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conversion_same_sign_widening_is_lossless() {
        assert_eq!(HirType::I8.conversion(&HirType::I64), Conversion::Lossless);
        assert_eq!(HirType::U16.conversion(&HirType::U32), Conversion::Lossless);
    }

    #[test]
    fn test_conversion_unsigned_into_a_wider_signed_is_lossless() {
        assert_eq!(HirType::U8.conversion(&HirType::I16), Conversion::Lossless);
        assert_eq!(HirType::U32.conversion(&HirType::I64), Conversion::Lossless);
    }

    #[test]
    fn test_conversion_sign_or_width_loss_is_narrowing() {
        assert_eq!(
            HirType::U32.conversion(&HirType::I32),
            Conversion::Narrowing
        );
        assert_eq!(
            HirType::I32.conversion(&HirType::U64),
            Conversion::Narrowing
        );
        assert_eq!(
            HirType::I64.conversion(&HirType::I32),
            Conversion::Narrowing
        );
    }

    #[test]
    fn test_conversion_integer_to_float_only_when_exact() {
        assert_eq!(HirType::I32.conversion(&HirType::F64), Conversion::Lossless);
        assert_eq!(HirType::I16.conversion(&HirType::F32), Conversion::Lossless);
        assert_eq!(
            HirType::I32.conversion(&HirType::F32),
            Conversion::Narrowing
        );
        assert_eq!(
            HirType::I64.conversion(&HirType::F64),
            Conversion::Narrowing
        );
    }

    #[test]
    fn test_conversion_float_to_integer_and_f64_to_f32_are_narrowing() {
        assert_eq!(
            HirType::F32.conversion(&HirType::I64),
            Conversion::Narrowing
        );
        assert_eq!(
            HirType::F64.conversion(&HirType::F32),
            Conversion::Narrowing
        );
        assert_eq!(HirType::F32.conversion(&HirType::F64), Conversion::Lossless);
    }

    #[test]
    fn test_conversion_non_numeric_pair_is_refused() {
        assert_eq!(HirType::Bool.conversion(&HirType::I32), Conversion::Refused);
        assert_eq!(HirType::I32.conversion(&HirType::Char), Conversion::Refused);
        assert_eq!(
            HirType::String.conversion(&HirType::F64),
            Conversion::Refused
        );
    }
}
