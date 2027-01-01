//! The element a vector lane holds, as far as a legality verdict can tell.
//!
//! Entry: the caller classifies each scalar type it meets into a [`Lane`].
//! Exit: the engine reads width and class only — never a type name — so a
//! consumer for another language reuses it unchanged.

/// What a lane's bits mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LaneClass {
    /// Two's-complement signed integer.
    Signed,
    /// Unsigned integer.
    Unsigned,
    /// IEEE-754 binary float.
    Float,
}

/// One lane: its width in bits and what they mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Lane {
    /// Width of one lane in bits.
    pub bits: u32,
    /// What the bits mean.
    pub class: LaneClass,
}

/// The widths a vector lane can have; any other width has no vector form.
const LANE_WIDTHS: [u32; 4] = [8, 16, 32, 64];

/// The widest lane any vector holds, in bits.
const WIDEST_LANE_BITS: u32 = 64;

/// The widest integer lane the baseline target converts to a float with a
/// packed instruction: a 32-bit signed lane has `cvtdq2ps`, and the narrower
/// lanes widen into it. A 64-bit lane, or a 32-bit unsigned one, has none.
const PACKED_INT_TO_FLOAT_BITS: u32 = 32;

impl Lane {
    /// The stand-in lane of a node the engine refuses before it reads the lane.
    pub const NONE: Lane = Lane {
        bits: 0,
        class: LaneClass::Signed,
    };

    /// `true` for a float lane.
    pub fn is_float(self) -> bool {
        matches!(self.class, LaneClass::Float)
    }

    /// `true` when converting this lane to `to` has a packed instruction on
    /// the baseline target, so a vector loop of it gains over the scalar one.
    ///
    /// A float into an integer is the scalar `as`, which saturates and reads a
    /// NaN as zero, and no packed instruction does that: LLVM expands it into
    /// one scalar conversion per lane. An integer of 64 bits, or an unsigned
    /// one of 32, has no packed conversion to a float either. Admitting them
    /// would add the vector prologue and the remainder to a loop that runs the
    /// same scalar work.
    pub fn has_packed_conversion_to(self, to: Lane) -> bool {
        match (self.class, to.class) {
            (LaneClass::Signed | LaneClass::Unsigned, LaneClass::Signed | LaneClass::Unsigned) => {
                true
            }
            (LaneClass::Float, LaneClass::Float) => true,
            (LaneClass::Float, LaneClass::Signed | LaneClass::Unsigned) => false,
            (LaneClass::Signed, LaneClass::Float) => self.bits <= PACKED_INT_TO_FLOAT_BITS,
            (LaneClass::Unsigned, LaneClass::Float) => self.bits < PACKED_INT_TO_FLOAT_BITS,
        }
    }

    /// `true` when both lanes are as many bits wide, whatever they mean: the
    /// one comparison a mask admits, since a mask has a width and no class.
    pub fn has_width_of(self, other: Lane) -> bool {
        self.bits == other.bits
    }

    /// `true` for an integer lane, signed or not.
    pub fn is_integer(self) -> bool {
        !self.is_float()
    }

    /// `true` when `value` is an integer this lane represents exactly: a
    /// literal compared against a lane must not wrap on its way in, or the
    /// comparison would test another number than the one written.
    pub fn can_hold(self, value: i128) -> bool {
        if self.bits == 0 || self.bits > WIDEST_LANE_BITS {
            return false;
        }

        let (lowest, highest) = match self.class {
            LaneClass::Signed => (-(1i128 << (self.bits - 1)), (1i128 << (self.bits - 1)) - 1),
            LaneClass::Unsigned => (0, (1i128 << self.bits) - 1),
            LaneClass::Float => return false,
        };
        (lowest..=highest).contains(&value)
    }

    /// `true` when a vector of this lane exists: a power-of-two width from a
    /// byte to a word, and for a float only the two widths IEEE defines here.
    pub fn is_vectorisable(self) -> bool {
        match self.class {
            LaneClass::Float => matches!(self.bits, 32 | 64),
            LaneClass::Signed | LaneClass::Unsigned => LANE_WIDTHS.contains(&self.bits),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lane_float_widths_are_the_two_ieee_ones() {
        let float = |bits| Lane {
            bits,
            class: LaneClass::Float,
        };
        assert!(float(32).is_vectorisable());
        assert!(float(64).is_vectorisable());
        assert!(!float(16).is_vectorisable());
    }

    #[test]
    fn test_lane_integer_widths_run_from_a_byte_to_a_word() {
        for bits in [8, 16, 32, 64] {
            let lane = Lane {
                bits,
                class: LaneClass::Unsigned,
            };
            assert!(lane.is_vectorisable(), "{bits}");
        }
        assert!(!Lane::NONE.is_vectorisable());
    }

    #[test]
    fn test_lane_can_hold_only_what_it_represents_exactly() {
        let signed = Lane {
            bits: 8,
            class: LaneClass::Signed,
        };
        let unsigned = Lane {
            bits: 8,
            class: LaneClass::Unsigned,
        };
        assert!(signed.can_hold(-128) && signed.can_hold(127));
        assert!(!signed.can_hold(128) && !signed.can_hold(-129));
        assert!(unsigned.can_hold(0) && unsigned.can_hold(255));
        assert!(!unsigned.can_hold(256) && !unsigned.can_hold(-1));
    }

    #[test]
    fn test_lane_can_hold_refuses_a_float_and_a_width_with_no_integer() {
        let float = Lane {
            bits: 32,
            class: LaneClass::Float,
        };
        assert!(!float.can_hold(1));
        assert!(!Lane::NONE.can_hold(0));
    }
}

#[cfg(test)]
mod conversion_tests {
    use super::*;

    const SIGNED_8: Lane = Lane {
        bits: 8,
        class: LaneClass::Signed,
    };
    const SIGNED_32: Lane = Lane {
        bits: 32,
        class: LaneClass::Signed,
    };
    const SIGNED_64: Lane = Lane {
        bits: 64,
        class: LaneClass::Signed,
    };
    const UNSIGNED_8: Lane = Lane {
        bits: 8,
        class: LaneClass::Unsigned,
    };
    const UNSIGNED_16: Lane = Lane {
        bits: 16,
        class: LaneClass::Unsigned,
    };
    const UNSIGNED_32: Lane = Lane {
        bits: 32,
        class: LaneClass::Unsigned,
    };
    const UNSIGNED_64: Lane = Lane {
        bits: 64,
        class: LaneClass::Unsigned,
    };
    const FLOAT_32: Lane = Lane {
        bits: 32,
        class: LaneClass::Float,
    };
    const FLOAT_64: Lane = Lane {
        bits: 64,
        class: LaneClass::Float,
    };

    #[test]
    fn test_lane_width_of_compares_bits_and_ignores_the_class() {
        assert!(SIGNED_32.has_width_of(FLOAT_32));
        assert!(UNSIGNED_32.has_width_of(SIGNED_32));
        assert!(!SIGNED_32.has_width_of(SIGNED_64));
        assert!(!FLOAT_32.has_width_of(FLOAT_64));
    }

    #[test]
    fn test_lane_width_of_a_stand_in_lane_matches_only_another_stand_in() {
        assert!(Lane::NONE.has_width_of(Lane::NONE));
        assert!(!Lane::NONE.has_width_of(SIGNED_8));
        assert!(!SIGNED_8.has_width_of(Lane::NONE));
    }

    #[test]
    fn test_lane_packed_conversion_from_an_integer_to_a_float_stops_at_32_bits_signed() {
        let cases = [
            (SIGNED_8, FLOAT_32, true),
            (UNSIGNED_16, FLOAT_32, true),
            (SIGNED_32, FLOAT_32, true),
            (UNSIGNED_32, FLOAT_32, false),
            (SIGNED_64, FLOAT_64, false),
            (UNSIGNED_64, FLOAT_64, false),
        ];
        for (from, to, packed) in cases {
            assert_eq!(
                from.has_packed_conversion_to(to),
                packed,
                "{from:?} -> {to:?}"
            );
        }
    }

    #[test]
    fn test_lane_packed_conversion_from_a_float_to_an_integer_is_never_packed() {
        for to in [SIGNED_8, UNSIGNED_8, SIGNED_32, UNSIGNED_64] {
            assert!(!FLOAT_32.has_packed_conversion_to(to), "{to:?}");
            assert!(!FLOAT_64.has_packed_conversion_to(to), "{to:?}");
        }
    }

    #[test]
    fn test_lane_packed_conversion_between_integers_and_between_floats_is_always_packed() {
        assert!(SIGNED_64.has_packed_conversion_to(UNSIGNED_8));
        assert!(UNSIGNED_64.has_packed_conversion_to(SIGNED_64));
        assert!(FLOAT_64.has_packed_conversion_to(FLOAT_32));
    }
}
