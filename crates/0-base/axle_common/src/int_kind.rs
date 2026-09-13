//! `IntKind` — a machine integer's width and signedness, and the arithmetic
//! that follows from them.
//!
//! # Why this is here and not in the type system
//!
//! Six parts of the compiler need to know what an integer type *means* to a
//! value: the lexer (does this literal fit?), sema's interval domain (what
//! window does a result wrap into?), the alias classifier, the CSE
//! fingerprinter, codegen (`sdiv` or `udiv`, `sext` or `zext`), and the
//! diagnostics that print a range back to the user. Each of them used to answer
//! it from its own `match` over the Axle type enum, which is six chances to
//! disagree — and the two that disagree silently are a wrong fingerprint (CSE
//! merges two trees that are not the same value) and a wrong alias class (TBAA
//! reorders a store past a load of the same address).
//!
//! So the question is asked once. `IntKind` is the *mechanism*: width plus
//! signedness, with the two's-complement algebra that follows. It names no Axle
//! type, so it lives at the layer every one of those six can see, and the
//! language's own enum maps onto it in exactly one place
//! (`axle_hir::HirType::int_kind`).
//!
//! # Entry / exit invariants
//!
//! Entry: a width the machine has — 8, 16, 32 or 64. [`IntKind::new`] is the
//! only constructor that takes a number, and it refuses anything else rather
//! than synthesising a window no type has.
//!
//! Exit: every answer is exact. [`IntKind::min`] / [`IntKind::max`] bound the
//! representable set, [`IntKind::contains`] decides membership, and
//! [`IntKind::wrap`] is the two's-complement result — the operation Axle's
//! arithmetic performs, so a caller reasoning about overflow reasons about the
//! same values the emitted code produces.
//!
//! `i128` throughout, because it is the one Rust integer that holds every
//! window this describes — `u64::MAX` does not fit in `i64`, and `i64::MIN`
//! does not fit in `u64`.

/// The widths a machine integer may have here.
///
/// Enumerated rather than a bare `u8` so a width no target has cannot be
/// constructed: the range algebra below is exact for these four and would
/// silently produce a wrong window for anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntBits {
    /// 8-bit — `i8` / `u8`.
    B8,
    /// 16-bit — `i16` / `u16`.
    B16,
    /// 32-bit — `i32` / `u32`.
    B32,
    /// 64-bit — `i64` / `u64`.
    B64,
}

impl IntBits {
    /// Every width, narrowest first — for a caller enumerating the family.
    pub const ALL: [IntBits; 4] = [IntBits::B8, IntBits::B16, IntBits::B32, IntBits::B64];

    /// The width as a bit count.
    pub const fn bits(self) -> u32 {
        match self {
            IntBits::B8 => 8,
            IntBits::B16 => 16,
            IntBits::B32 => 32,
            IntBits::B64 => 64,
        }
    }

    /// The width as a byte count — the reading a memory layout asks for, where
    /// [`Self::bits`] is the one an LLVM type asks for.
    ///
    /// Signed, unlike `bits`, because the layouts that ask are header offsets:
    /// a `Shared<T>` field sits *before* the user pointer, so the arithmetic it
    /// feeds is negative and a `usize` there would be cast at every use.
    pub const fn bytes(self) -> i64 {
        self.bits() as i64 / 8
    }

    /// The width holding `bits`, or `None` when no machine integer has it.
    pub const fn from_bits(bits: u32) -> Option<IntBits> {
        match bits {
            8 => Some(IntBits::B8),
            16 => Some(IntBits::B16),
            32 => Some(IntBits::B32),
            64 => Some(IntBits::B64),
            _ => None,
        }
    }
}

/// A machine integer: how wide, and whether its top bit is a sign.
///
/// Two fields and no third: everything else about an integer type — its name,
/// its LLVM spelling, whether the language admits it — belongs to the layer
/// that owns the type, not to the value algebra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntKind {
    bits: IntBits,
    signed: bool,
}

impl IntKind {
    /// `i8`.
    pub const I8: IntKind = IntKind::of(IntBits::B8, true);
    /// `i16`.
    pub const I16: IntKind = IntKind::of(IntBits::B16, true);
    /// `i32`.
    pub const I32: IntKind = IntKind::of(IntBits::B32, true);
    /// `i64`.
    pub const I64: IntKind = IntKind::of(IntBits::B64, true);
    /// `u8`.
    pub const U8: IntKind = IntKind::of(IntBits::B8, false);
    /// `u16`.
    pub const U16: IntKind = IntKind::of(IntBits::B16, false);
    /// `u32`.
    pub const U32: IntKind = IntKind::of(IntBits::B32, false);
    /// `u64`.
    pub const U64: IntKind = IntKind::of(IntBits::B64, false);

    /// Every kind, so a caller enumerating the family cannot miss one.
    ///
    /// Ordered signed-then-unsigned, each narrowest first, which is the order a
    /// reader expects and the order a generated table reads in.
    pub const ALL: [IntKind; 8] = [
        IntKind::I8,
        IntKind::I16,
        IntKind::I32,
        IntKind::I64,
        IntKind::U8,
        IntKind::U16,
        IntKind::U32,
        IntKind::U64,
    ];

    /// The kind of this width and signedness.
    pub const fn of(bits: IntBits, signed: bool) -> IntKind {
        IntKind { bits, signed }
    }

    /// The kind `bits` wide with this signedness, or `None` when no machine
    /// integer is that wide.
    pub const fn new(bits: u32, signed: bool) -> Option<IntKind> {
        match IntBits::from_bits(bits) {
            Some(b) => Some(IntKind::of(b, signed)),
            None => None,
        }
    }

    /// How wide.
    pub const fn width(self) -> IntBits {
        self.bits
    }

    /// How wide, as a bit count — for the callers that hand a width to LLVM.
    pub const fn bits(self) -> u32 {
        self.bits.bits()
    }

    /// Whether the top bit is a sign.
    ///
    /// The one question that selects between two different machine
    /// instructions for the same operator (`sdiv`/`udiv`, `ashr`/`lshr`,
    /// `slt`/`ult`, `sext`/`zext`), so a caller reading it is choosing an
    /// instruction, not describing a type.
    pub const fn is_signed(self) -> bool {
        self.signed
    }

    /// The same width, with the opposite signedness — the sibling an integer
    /// cast of equal width converts to, and the pair that must share an alias
    /// class because they describe the same bytes.
    pub const fn flip_sign(self) -> IntKind {
        IntKind::of(self.bits, !self.signed)
    }

    /// Smallest representable value.
    pub const fn min(self) -> i128 {
        if self.signed {
            -(1i128 << (self.bits.bits() - 1))
        } else {
            0
        }
    }

    /// Largest representable value.
    pub const fn max(self) -> i128 {
        if self.signed {
            (1i128 << (self.bits.bits() - 1)) - 1
        } else {
            (1i128 << self.bits.bits()) - 1
        }
    }

    /// Whether `v` is representable.
    pub const fn contains(self, v: i128) -> bool {
        v >= self.min() && v <= self.max()
    }

    /// `v` reduced into this kind's window the way the hardware reduces it.
    ///
    /// Two's-complement, which is what Axle's arithmetic does: `int_add` and
    /// its siblings emit an LLVM `add` with no `nsw`/`nuw`, so a sum that
    /// leaves the window is not undefined, it is this value. An analysis that
    /// models overflow any other way would be describing a different program.
    pub const fn wrap(self, v: i128) -> i128 {
        let bits = self.bits.bits();
        // The low `bits` bits, as a non-negative number.
        let modulus = 1i128 << bits;
        let low = v & (modulus - 1);
        if self.signed && low > self.max() {
            low - modulus
        } else {
            low
        }
    }

    /// Whether every value of `self` is representable in `wider` — the
    /// question a widening conversion asks, and the one that decides whether it
    /// can be done without a diagnostic.
    ///
    /// Note the asymmetry the signedness creates: `u32` fits `i64` but not
    /// `i32`, and `i32` fits no unsigned kind at all, because a negative value
    /// is representable in none of them.
    pub const fn fits_in(self, wider: IntKind) -> bool {
        wider.min() <= self.min() && self.max() <= wider.max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A byte count is the bit count over eight, at every width, and it is
    /// what the machine's own types measure — a layout built on a byte width
    /// that disagreed with `size_of` would address between two fields.
    #[test]
    fn test_int_bits_bytes_agree_with_the_machine() {
        for w in IntBits::ALL {
            assert_eq!(w.bytes() * 8, i64::from(w.bits()), "{w:?}");
        }
        assert_eq!(IntBits::B8.bytes(), size_of::<u8>() as i64);
        assert_eq!(IntBits::B16.bytes(), size_of::<u16>() as i64);
        assert_eq!(IntBits::B32.bytes(), size_of::<u32>() as i64);
        assert_eq!(IntBits::B64.bytes(), size_of::<u64>() as i64);
    }

    #[test]
    fn test_int_kind_windows_match_the_rust_primitives() {
        assert_eq!(IntKind::I8.min(), i8::MIN as i128);
        assert_eq!(IntKind::I8.max(), i8::MAX as i128);
        assert_eq!(IntKind::I64.min(), i64::MIN as i128);
        assert_eq!(IntKind::I64.max(), i64::MAX as i128);
        assert_eq!(IntKind::U8.min(), 0);
        assert_eq!(IntKind::U8.max(), u8::MAX as i128);
        // The window that does not fit in an `i64`, and the reason every value
        // in this module is an `i128`.
        assert_eq!(IntKind::U64.max(), u64::MAX as i128);
        assert_eq!(IntKind::U64.min(), 0);
    }

    #[test]
    fn test_int_kind_contains_agrees_with_its_own_bounds() {
        for k in IntKind::ALL {
            assert!(k.contains(k.min()), "{k:?} excludes its own minimum");
            assert!(k.contains(k.max()), "{k:?} excludes its own maximum");
            assert!(!k.contains(k.min() - 1), "{k:?} admits one below");
            assert!(!k.contains(k.max() + 1), "{k:?} admits one above");
        }
    }

    /// `wrap` is the identity exactly on the representable set, or the analysis
    /// that leans on it would model a value the hardware never produces.
    #[test]
    fn test_int_kind_wrap_is_the_identity_inside_the_window() {
        for k in IntKind::ALL {
            for v in [k.min(), k.min() + 1, 0, k.max() - 1, k.max()] {
                assert_eq!(k.wrap(v), v, "{k:?} moved a representable {v}");
            }
        }
    }

    /// The two directions the hardware actually wraps, spelled out rather than
    /// derived, so a rewrite of `wrap` has something to answer to.
    #[test]
    fn test_int_kind_wrap_matches_twos_complement_at_each_edge() {
        assert_eq!(IntKind::I8.wrap(128), -128);
        assert_eq!(IntKind::I8.wrap(-129), 127);
        assert_eq!(IntKind::U8.wrap(256), 0);
        assert_eq!(IntKind::U8.wrap(-1), 255);
        assert_eq!(IntKind::I32.wrap(i32::MAX as i128 + 1), i32::MIN as i128);
        assert_eq!(IntKind::U32.wrap(-1), u32::MAX as i128);
        assert_eq!(IntKind::U64.wrap(-1), u64::MAX as i128);
        assert_eq!(IntKind::I64.wrap(i64::MAX as i128 + 1), i64::MIN as i128);
    }

    /// Wrapping lands inside the window for every input, which is what makes it
    /// safe to compose without re-checking.
    #[test]
    fn test_int_kind_wrap_always_lands_in_the_window() {
        for k in IntKind::ALL {
            for v in [
                i128::from(i64::MIN),
                -1,
                0,
                1,
                i128::from(u64::MAX),
                k.max() + 7,
                k.min() - 7,
            ] {
                assert!(
                    k.contains(k.wrap(v)),
                    "{k:?}.wrap({v}) left the window at {}",
                    k.wrap(v)
                );
            }
        }
    }

    /// The asymmetry a widening conversion has to respect. Stated as cases
    /// rather than a rule, because the tempting rule — "wider bits always
    /// fits" — is false in both directions here.
    #[test]
    fn test_int_kind_fits_in_respects_signedness_not_only_width() {
        assert!(IntKind::U32.fits_in(IntKind::I64));
        assert!(
            !IntKind::U32.fits_in(IntKind::I32),
            "the top bit has nowhere"
        );
        assert!(!IntKind::U64.fits_in(IntKind::I64));
        assert!(!IntKind::I32.fits_in(IntKind::U64), "no negative fits");
        assert!(IntKind::U8.fits_in(IntKind::U16));
        assert!(IntKind::I8.fits_in(IntKind::I16));
        for k in IntKind::ALL {
            assert!(k.fits_in(k), "{k:?} does not fit itself");
        }
    }

    #[test]
    fn test_int_kind_flip_sign_keeps_the_width_and_pairs_back() {
        for k in IntKind::ALL {
            assert_eq!(k.flip_sign().width(), k.width());
            assert_ne!(k.flip_sign().is_signed(), k.is_signed());
            assert_eq!(k.flip_sign().flip_sign(), k);
        }
    }

    #[test]
    fn test_int_kind_new_refuses_a_width_no_machine_integer_has() {
        assert_eq!(IntKind::new(32, true), Some(IntKind::I32));
        assert_eq!(IntKind::new(64, false), Some(IntKind::U64));
        for bits in [0, 1, 7, 24, 63, 65, 128] {
            assert_eq!(IntKind::new(bits, true), None, "{bits} is not a width");
        }
    }

    /// `ALL` is what a caller enumerates the family from, so a kind missing
    /// from it is a case nobody can discover.
    #[test]
    fn test_int_kind_all_holds_every_width_in_both_signednesses() {
        assert_eq!(IntKind::ALL.len(), IntBits::ALL.len() * 2);
        for bits in IntBits::ALL {
            for signed in [true, false] {
                assert!(
                    IntKind::ALL.contains(&IntKind::of(bits, signed)),
                    "{bits:?} signed={signed} is missing from ALL"
                );
            }
        }
    }
}
