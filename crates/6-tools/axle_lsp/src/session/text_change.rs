//! What an edit left untouched, and where an untouched place used to be.
//!
//! A re-analysis takes longer than the hand takes to move the mouse. Until it
//! lands, a place the edit did not reach still means what it meant, so a query on
//! it can be answered from the text that was analysed, at the offset it had there.
//!
//! Entry: the text before and after. Exit: an offset of the old text, or `None`
//! for a place the edit touches, about which the old analysis knows nothing.

use super::word::word_around;

/// One edit: the two texts, and the part of the new one it wrote.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextChange<'t> {
    old: &'t str,
    new: &'t str,
    /// Everything before this offset is the same in both texts.
    start: usize,
    /// Everything from this offset of the new text on is the same in both.
    end: usize,
}

impl<'t> TextChange<'t> {
    /// The smallest single replacement that turns `old` into `new`.
    pub(crate) fn between(old: &'t str, new: &'t str) -> Self {
        let (before, after) = (old.as_bytes(), new.as_bytes());
        let start = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let kept_tail = before[start..]
            .iter()
            .rev()
            .zip(after[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        Self {
            old,
            new,
            start,
            end: after.len() - kept_tail,
        }
    }

    /// Where byte `offset` of the new text sat in the old one.
    ///
    /// The whole word there must be the same in both: a letter added to a name
    /// leaves its other letters in place, and makes another name.
    pub(crate) fn origin_of(&self, offset: usize) -> Option<usize> {
        let word = word_around(self.new, offset)?;
        let origin = if word.end <= self.start {
            offset
        } else if word.start >= self.end {
            offset + self.old.len() - self.new.len()
        } else {
            return None;
        };
        let origin_word = word_around(self.old, origin)?;
        (self.old.get(origin_word) == self.new.get(word)).then_some(origin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the first `needle` of `new` sat in `old`.
    fn origin(old: &str, new: &str, needle: &str) -> Option<usize> {
        let offset = new.find(needle).expect("the needle is in the new text");
        TextChange::between(old, new).origin_of(offset)
    }

    #[test]
    fn test_origin_of_a_word_before_the_edit_keeps_its_offset() {
        assert_eq!(origin("alpha beta", "alpha beta gamma", "alpha"), Some(0));
    }

    #[test]
    fn test_origin_of_a_word_after_the_edit_moves_back() {
        assert_eq!(origin("a; gamma", "a; bb; gamma", "gamma"), Some(3));
        assert_eq!(origin("a; bb; gamma", "a; gamma", "gamma"), Some(7));
    }

    #[test]
    fn test_origin_of_a_word_the_edit_touches_is_unknown() {
        assert_eq!(origin("let foo = 1;", "let foob = 1;", "foob"), None);
        assert_eq!(origin("let foob = 1;", "let foo = 1;", "foo"), None);
        assert_eq!(origin("let oob = 1;", "let foob = 1;", "foob"), None);
        assert_eq!(origin("x = one;", "x = two;", "two"), None);
    }

    #[test]
    fn test_origin_of_any_offset_of_an_unchanged_text_is_itself() {
        let text = "fn f() {}";
        let change = TextChange::between(text, text);
        for offset in 0..=text.len() {
            assert_eq!(change.origin_of(offset), Some(offset));
        }
    }

    #[test]
    fn test_origin_of_survives_repeated_and_multibyte_text() {
        assert_eq!(origin("aa aa z", "aa aa aa z", "z"), Some(6));
        assert_eq!(origin("é; name", "è; name", "name"), Some(4));
        assert_eq!(origin("", "name", "name"), None);
    }

    #[test]
    fn test_origin_of_an_offset_inside_a_character_is_unknown() {
        let change = TextChange::between("é a", "é b");
        assert_eq!(change.origin_of(1), None);
        assert_eq!(change.origin_of(99), None);
    }
}
