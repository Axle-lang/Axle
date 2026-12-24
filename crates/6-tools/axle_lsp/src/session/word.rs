//! The word a place of a text is in.

use std::ops::Range;

/// The run of identifier characters touching `offset`, empty between two other
/// characters. `None` when `offset` is no boundary of `text`.
pub(crate) fn word_around(text: &str, offset: usize) -> Option<Range<usize>> {
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    let length_of = |letters: &mut dyn Iterator<Item = char>| -> usize {
        letters.take_while(is_word).map(char::len_utf8).sum()
    };
    let (before, after) = (text.get(..offset)?, text.get(offset..)?);
    let start = offset - length_of(&mut before.chars().rev());
    let end = offset + length_of(&mut after.chars());
    Some(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_word_around_covers_the_word_from_any_of_its_edges() {
        let text = "let é_1 = 2;";
        let word = 4..8;
        assert_eq!(word_around(text, word.start), Some(word.clone()));
        assert_eq!(word_around(text, word.end), Some(word));
    }

    #[test]
    fn test_word_around_is_empty_between_two_other_characters() {
        assert_eq!(word_around("a  b", 2), Some(2..2));
    }

    #[test]
    fn test_word_around_refuses_a_place_inside_a_character_or_past_the_end() {
        assert_eq!(word_around("é", 1), None);
        assert_eq!(word_around("a", 9), None);
    }
}
