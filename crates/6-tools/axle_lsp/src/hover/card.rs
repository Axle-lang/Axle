//! The Markdown a hover is made of: one line of code, then sections under rules.
//!
//! Every hover is built here, so two of them never differ in how they are laid
//! out, only in what they say.

use tower_lsp::lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind};

const SECTION_BREAK: &str = "\n\n---\n\n";

/// A hover being written, most important part first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Card {
    markdown: String,
}

impl Card {
    /// A card that opens on `code`: a signature, a type or a declaration head.
    pub(super) fn of_code(code: &str) -> Self {
        Self {
            markdown: format!("```axle\n{code}\n```"),
        }
    }

    /// A card whose text is already written.
    pub(super) fn of_markdown(markdown: String) -> Self {
        Self { markdown }
    }

    /// Say what the code above is, in italics under it.
    pub(super) fn with_role(mut self, role: &str) -> Self {
        self.markdown.push_str(&format!("\n\n*{role}*"));
        self
    }

    /// Add `section` under a rule; nothing when there is none.
    pub(super) fn with_section(mut self, section: Option<String>) -> Self {
        if let Some(section) = section {
            self.markdown.push_str(SECTION_BREAK);
            self.markdown.push_str(&section);
        }
        self
    }

    pub(super) fn into_hover(self) -> Hover {
        Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: self.markdown,
            }),
            range: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_card_separates_its_sections_and_skips_a_missing_one() {
        let card = Card::of_code("i32")
            .with_role("local binding")
            .with_section(None)
            .with_section(Some("first".into()))
            .with_section(Some("second".into()));
        assert_eq!(
            card.markdown,
            "```axle\ni32\n```\n\n*local binding*\n\n---\n\nfirst\n\n---\n\nsecond"
        );
    }
}
