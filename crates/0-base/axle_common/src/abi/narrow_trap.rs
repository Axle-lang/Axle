//! How `axle_panic_narrow`'s three words are read.
//!
//! The trap takes the refused value and the window it missed as three `i64`s,
//! and their reading is not `i64`: a `u64` bound does not fit one, and printing
//! it signed reports `0..=-1`. So a fourth word carries the reading — one bit
//! for the value, one for the window.
//!
//! Both ends of that word live here. Codegen builds it when it emits the call;
//! the runtime takes it apart when the trap fires. A compiler that wrote bit 1
//! where the runtime reads bit 0 would print a plausible wrong number, and
//! nothing would go red — which is why neither side spells the bits itself.

/// The reading of the words `axle_panic_narrow` prints.
///
/// A newtype rather than a bare `i64`, built from two [`Reading`]s rather than
/// two positional `bool`s: both halves have one type, and an inverted pair is a
/// wrong number rather than a compile error — the failure this module exists to
/// prevent (CONV-015 / CONV-016). The wrapped `i64` is the ABI, unwrapped once
/// at each boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Readings {
    /// The fourth trap word, as the ABI carries it.
    word: i64,
}

/// How one side of the trap, the value or the window, is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// The words are `i64`s.
    Signed,
    /// The words are `u64`s.
    Unsigned,
}

/// The value is a `u64`.
pub const VALUE_IS_UNSIGNED: i64 = 1;
/// The window's two bounds are `u64`s.
pub const WINDOW_IS_UNSIGNED: i64 = 2;

impl Readings {
    /// The reading of a value and a window read as stated.
    pub fn new(value: Reading, window: Reading) -> Self {
        let value_bit = match value {
            Reading::Unsigned => VALUE_IS_UNSIGNED,
            Reading::Signed => 0,
        };
        let window_bit = match window {
            Reading::Unsigned => WINDOW_IS_UNSIGNED,
            Reading::Signed => 0,
        };
        Self {
            word: value_bit | window_bit,
        }
    }

    /// The word as the trap's fourth argument.
    pub fn word(self) -> i64 {
        self.word
    }

    /// The reading carried by a word the trap was called with.
    pub fn from_word(word: i64) -> Self {
        Self { word }
    }

    /// Whether the value word is a `u64`.
    pub fn value_is_unsigned(self) -> bool {
        self.word & VALUE_IS_UNSIGNED != 0
    }

    /// Whether the window's bounds are `u64`s.
    pub fn window_is_unsigned(self) -> bool {
        self.word & WINDOW_IS_UNSIGNED != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_readings_round_trips_each_side_independently() {
        for value in [Reading::Signed, Reading::Unsigned] {
            for window in [Reading::Signed, Reading::Unsigned] {
                let r = Readings::from_word(Readings::new(value, window).word());
                assert_eq!(r.value_is_unsigned(), value == Reading::Unsigned);
                assert_eq!(r.window_is_unsigned(), window == Reading::Unsigned);
            }
        }
    }

    #[test]
    fn test_readings_of_two_signed_words_is_zero() {
        assert_eq!(Readings::new(Reading::Signed, Reading::Signed).word(), 0);
    }

    /// The two bits are distinct, so an inverted pair is a different word —
    /// which is what makes the round-trip above an assertion and not an
    /// identity that would hold for one shared bit.
    #[test]
    fn test_readings_bits_are_distinct() {
        assert_ne!(
            Readings::new(Reading::Unsigned, Reading::Signed).word(),
            Readings::new(Reading::Signed, Reading::Unsigned).word()
        );
    }
}
