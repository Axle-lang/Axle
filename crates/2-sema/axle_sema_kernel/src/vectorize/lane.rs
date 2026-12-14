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
