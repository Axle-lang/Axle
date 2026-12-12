//! `range(iN lo, hi)` — a promise about the values an integer parameter or result
//! takes, and the one place the attribute is built.
//!
//! inkwell has no constructor for a constant-range attribute, so the attribute is
//! created through `llvm-sys` here, behind [`ValueRange`], whose only constructor
//! refuses every set LLVM's verifier would reject. The caller owes the promise's
//! *soundness*: a value outside the range is `poison`, and branching on it is
//! undefined behaviour. The kernel assembles what it is told.
//!
//! Entry: a machine integer kind and an inclusive window. Exit: an attribute of
//! that integer's width over the half-open set `[lower, upper)` LLVM spells, taken
//! modulo `2^width` so a window that ends at the top of its type wraps to an
//! `upper` of zero or of the type's minimum instead of overflowing.

// The crate is `deny(unsafe_code)`; this module is one of its audited
// exemptions (the crate README lists them and says why `deny` rather than
// `forbid`). It exists so the raw constant-range constructor is written once
// here instead of at every back-end site that states a range.
#![allow(unsafe_code)]

use inkwell::attributes::Attribute;
use inkwell::context::Context;
use inkwell::llvm_sys::core::LLVMCreateConstantRangeAttribute;

use axle_common::{IntBits, IntKind};

use super::labels::LL_RANGE;
use crate::builder::Repr;

/// The values an integer takes, as LLVM states them: the half-open set
/// `[lower, upper)` over an integer of `bits` bits, read modulo `2^bits`.
///
/// Neither the empty set nor the full set is a range: LLVM refuses an attribute
/// whose two ends are equal, and the full set states nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueRange {
    bits: IntBits,
    lower: u64,
    upper: u64,
}

impl ValueRange {
    /// The range of the values `lo` through `hi`, both inclusive, of an integer of
    /// `kind` — `None` when the window states nothing LLVM accepts: reversed,
    /// reaching outside `kind`, or covering all of it.
    #[must_use = "`None` means LLVM accepts no range attribute for this window"]
    pub fn of(kind: IntKind, lo: i128, hi: i128) -> Option<Self> {
        let ordered = lo <= hi;
        let inside = kind.contains(lo) && kind.contains(hi);
        let covers_everything = lo == kind.min() && hi == kind.max();
        match ordered && inside && !covers_everything {
            true => Some(Self::wrapped(kind.width(), lo, hi)),
            false => None,
        }
    }

    /// The `bits`-wide range from `lo` up to and including `hi`, ends reduced
    /// modulo `2^bits`. The caller has checked the window is a proper subset.
    fn wrapped(bits: IntBits, lo: i128, hi: i128) -> Self {
        let mask = (1u128 << bits.bits()) - 1;
        Self {
            bits,
            // Two's complement: a negative bound keeps its low `bits` bits.
            lower: (lo as u128 & mask) as u64,
            // One past `hi`, which wraps to zero at the top of an unsigned type
            // and to the signed minimum at the top of a signed one.
            upper: ((hi + 1) as u128 & mask) as u64,
        }
    }

    /// The width of the integer the range is over.
    pub fn bits(self) -> IntBits {
        self.bits
    }

    /// The first value of the set, as the low `bits` bits of a word.
    pub fn lower(self) -> u64 {
        self.lower
    }

    /// The first value past the set, as the low `bits` bits of a word. Wraps: it
    /// is below `lower` for a set that reaches the top of its type.
    pub fn upper(self) -> u64 {
        self.upper
    }

    /// Whether `slot` is an integer of this range's width — the one slot shape
    /// LLVM accepts the attribute on.
    pub(crate) fn describes(self, slot: Option<Repr<'_>>) -> bool {
        slot.and_then(Repr::as_int)
            .is_some_and(|int| int.bits() == self.bits.bits())
    }

    /// The `range` attribute for this set, created in `context`.
    pub(crate) fn attribute(self, context: &Context) -> Attribute {
        let kind_id = Attribute::get_named_enum_kind_id(LL_RANGE);
        // One word covers every width this back end has (at most 64 bits), which
        // is the length `LLVMCreateConstantRangeAttribute` reads from each array.
        let lower = [self.lower];
        let upper = [self.upper];
        // SAFETY: `context` is a live context, `kind_id` is the id LLVM resolves
        // for `range`, a constant-range attribute kind, and `lower` / `upper` are
        // one-element arrays alive for the call, which is as many words as
        // `bits.bits() <= 64` needs. LLVM copies the values into the attribute,
        // and `Attribute::new` takes the handle it returns, owned by the context.
        unsafe {
            Attribute::new(LLVMCreateConstantRangeAttribute(
                context.raw(),
                kind_id,
                self.bits.bits(),
                lower.as_ptr(),
                upper.as_ptr(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(kind: IntKind, lo: i128, hi: i128) -> (u64, u64) {
        let r = ValueRange::of(kind, lo, hi).expect("a proper window is a range");
        (r.lower(), r.upper())
    }

    /// `0..28` is the half-open set `[0, 28)`.
    #[test]
    fn test_of_inclusive_window_ends_one_past_its_top() {
        assert_eq!(range(IntKind::I32, 0, 27), (0, 28));
        let width = ValueRange::of(IntKind::I32, 0, 27).map(ValueRange::bits);
        assert_eq!(width, Some(IntBits::B32));
    }

    /// A negative lower bound keeps its low bits, so `-5..5` is `[0xFFFFFFFB, 5)`.
    #[test]
    fn test_of_negative_lower_bound_is_its_twos_complement() {
        assert_eq!(range(IntKind::I32, -5, 4), (0xFFFF_FFFB, 5));
        assert_eq!(range(IntKind::I8, -5, 4), (0xFB, 5));
    }

    /// The window `i64<..=MAX>` ends one past the largest value, which is the
    /// signed minimum read as unsigned — not an overflow, not an empty set.
    #[test]
    fn test_of_window_reaching_the_signed_maximum_wraps_its_end() {
        assert_eq!(range(IntKind::I64, 0, i64::MAX as i128), (0, 1 << 63));
        assert_eq!(
            range(IntKind::I64, -5, i64::MAX as i128),
            (-5i64 as u64, 1 << 63)
        );
    }

    /// An unsigned window up to the type maximum ends at zero: `[1, 0)` is
    /// `1..=255`, and LLVM accepts it because the ends differ.
    #[test]
    fn test_of_window_reaching_the_unsigned_maximum_ends_at_zero() {
        assert_eq!(range(IntKind::U8, 1, 255), (1, 0));
        assert_eq!(range(IntKind::U64, 1, u64::MAX as i128), (1, 0));
        assert_eq!(range(IntKind::U8, 0, 254), (0, 255));
    }

    /// One value is a set of one: `3..4` is `[3, 4)`.
    #[test]
    fn test_of_single_value_window_is_a_proper_range() {
        assert_eq!(range(IntKind::I32, 3, 3), (3, 4));
        assert_eq!(range(IntKind::U8, 255, 255), (255, 0));
        assert_eq!(range(IntKind::I8, 127, 127), (127, 0x80));
    }

    /// The full set states nothing and LLVM rejects equal ends, so the whole
    /// type is no range — at every width and both signs.
    #[test]
    fn test_of_window_covering_its_whole_type_is_refused() {
        for kind in IntKind::ALL {
            let whole = ValueRange::of(kind, kind.min(), kind.max());
            assert_eq!(whole, None, "{kind:?}");
        }
    }

    /// Reversed, or reaching outside the integer: no range, never a wrapped one.
    #[test]
    fn test_of_malformed_window_is_refused() {
        assert_eq!(ValueRange::of(IntKind::I32, 9, 3), None);
        assert_eq!(ValueRange::of(IntKind::U8, 0, 300), None);
        assert_eq!(ValueRange::of(IntKind::U8, -1, 3), None);
        assert_eq!(ValueRange::of(IntKind::I8, -129, 0), None);
    }

    /// The set a wrapped range names is exactly the window: every value inside is
    /// a member and the value on either side is not.
    #[test]
    fn test_of_range_membership_matches_the_window_at_every_width() {
        let member = |r: ValueRange, v: i128| -> bool {
            let mask = u64::MAX >> (64 - r.bits().bits());
            // LLVM's membership for a wrapping set: `v - lower < upper - lower`.
            let offset = (v as u64).wrapping_sub(r.lower()) & mask;
            let size = r.upper().wrapping_sub(r.lower()) & mask;
            offset < size
        };
        for kind in IntKind::ALL {
            for (lo, hi) in [(kind.min(), kind.max() - 1), (kind.min() + 1, kind.max())] {
                let r = ValueRange::of(kind, lo, hi).expect("a proper window");
                assert!(member(r, lo) && member(r, hi), "{kind:?} {lo}..={hi}");
                if lo > kind.min() {
                    assert!(!member(r, lo - 1), "{kind:?} below {lo}");
                }
                if hi < kind.max() {
                    assert!(!member(r, hi + 1), "{kind:?} above {hi}");
                }
            }
        }
    }
}
