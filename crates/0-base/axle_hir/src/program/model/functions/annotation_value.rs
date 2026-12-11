//! The values an axis annotation names — `@float(fast)`, `@heat(cold)`,
//! `@layout(packed)`, `@wait(parks)`.
//!
//! An axis is one question a declaration may answer, with a closed set of
//! answers: the floating-point mode, how often the function runs. Writing the
//! answer as the annotation's value rather than as an annotation of its own
//! makes two answers to one question a single malformed annotation instead of
//! two annotations that contradict each other.
//!
//! The words are the language's surface for the HIR's own variants, so they
//! are spelled here, beside the enums, and nowhere else: sema decodes a
//! written value through [`AnnotationValue::from_word`] and lists the
//! accepted ones from [`AnnotationValue::WORDS`] in its diagnostics.

use axle_hir_core::ty::RecordPacking;
use axle_hir_core::verdict::{FpMode, Heat, InlineRequest, Wait};

/// The `@wait` word for a native whose call may park its caller.
const WAIT_PARKS: &str = "parks";

/// A HIR enum an axis annotation writes, decoded from the word in the
/// annotation's parentheses.
pub trait AnnotationValue: Sized {
    /// Every word the axis accepts, in the order a diagnostic lists them.
    const WORDS: &'static [&'static str];

    /// The value `word` names, or `None` for a word the axis does not have.
    fn from_word(word: &str) -> Option<Self>;
}

impl AnnotationValue for FpMode {
    const WORDS: &'static [&'static str] = &["fast", "strict", "contract"];

    fn from_word(word: &str) -> Option<Self> {
        match word {
            "fast" => Some(FpMode::Fast),
            "strict" => Some(FpMode::Strict),
            "contract" => Some(FpMode::Contract),
            _ => None,
        }
    }
}

/// `Unmarked` has no word: it is what a function that says nothing gets.
impl AnnotationValue for Heat {
    const WORDS: &'static [&'static str] = &["cold"];

    fn from_word(word: &str) -> Option<Self> {
        match word {
            "cold" => Some(Heat::Cold),
            _ => None,
        }
    }
}

/// `Unmarked` has no word: it is what a function that says nothing gets.
impl AnnotationValue for InlineRequest {
    const WORDS: &'static [&'static str] = &["always", "never"];

    fn from_word(word: &str) -> Option<Self> {
        match word {
            "always" => Some(InlineRequest::Always),
            "never" => Some(InlineRequest::Never),
            _ => None,
        }
    }
}

/// `Returns` has no word: it is what a function that says nothing gets.
impl AnnotationValue for Wait {
    const WORDS: &'static [&'static str] = &[WAIT_PARKS];

    fn from_word(word: &str) -> Option<Self> {
        match word {
            WAIT_PARKS => Some(Wait::Parks),
            _ => None,
        }
    }
}

/// `Padded` has no word: it is what a record that says nothing gets.
impl AnnotationValue for RecordPacking {
    const WORDS: &'static [&'static str] = &["packed"];

    fn from_word(word: &str) -> Option<Self> {
        match word {
            "packed" => Some(RecordPacking::Packed),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;

    use super::*;

    /// Every listed word decodes, to a distinct value: a word in the list
    /// that `from_word` refuses would be offered to the user and then
    /// rejected, and two words for one value would be a synonym nobody chose.
    fn assert_words_decode_to_distinct_values<T: AnnotationValue + Debug + PartialEq>() {
        let values: Vec<T> = T::WORDS
            .iter()
            .map(|w| T::from_word(w).unwrap_or_else(|| panic!("`{w}` is listed but refused")))
            .collect();
        for (i, a) in values.iter().enumerate() {
            assert!(!values[i + 1..].contains(a), "{a:?} has two words");
        }
    }

    #[test]
    fn test_fp_mode_words_decode_to_distinct_values() {
        assert_words_decode_to_distinct_values::<FpMode>();
        assert_eq!(FpMode::from_word("fastmath"), None);
    }

    #[test]
    fn test_record_packing_words_decode_to_distinct_values() {
        assert_words_decode_to_distinct_values::<RecordPacking>();
        assert_eq!(RecordPacking::from_word("padded"), None);
    }

    #[test]
    fn test_wait_words_decode_to_distinct_values() {
        assert_words_decode_to_distinct_values::<Wait>();
        assert_eq!(Wait::from_word("returns"), None);
    }

    #[test]
    fn test_heat_words_decode_to_distinct_values() {
        assert_words_decode_to_distinct_values::<Heat>();
        assert_eq!(Heat::from_word("unmarked"), None);
    }
}
