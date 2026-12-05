//! The doc-comment tag vocabulary: the one table the doc renderer and the
//! `@` completion read, so a tag the renderer understands is a tag the editor
//! can propose, and the reverse.
//!
//! Entry: a tag spelling (`param`, `return`, …) without its `@`. Exit: the
//! tag's role in a rendered doc, whether its first word names something, and
//! the usage line the completion shows.

/// What a tag contributes to the rendered documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocTagRole {
    /// Describes one parameter: `@param <name> <description>`.
    Parameter,
    /// Describes the return value.
    Returns,
    /// Describes one exception type the callee may raise.
    Throws,
    /// Carried in the source and offered by completion, not rendered as a
    /// section of its own.
    Informational,
}

/// Whether completion proposes a spelling or only the renderer reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocTagSpelling {
    /// Proposed after an `@`.
    Canonical,
    /// Read when written, never proposed: a second spelling of a canonical tag.
    Alias,
}

/// One doc tag.
#[derive(Debug, Clone, Copy)]
pub struct DocTag {
    /// The spelling after the `@`.
    pub name: &'static str,
    /// The usage line completion shows beside the proposal.
    pub usage: &'static str,
    /// What the tag contributes to the rendered documentation.
    pub role: DocTagRole,
    /// Whether completion proposes the spelling.
    pub spelling: DocTagSpelling,
}

impl DocTag {
    /// The tag spelled `name`, or `None` for an unknown tag.
    pub fn named(name: &str) -> Option<&'static DocTag> {
        DOC_TAGS.iter().find(|tag| tag.name == name)
    }

    /// Whether the first word of the tag's body names what it describes (a
    /// parameter, an exception type) rather than starting the description.
    pub fn names_subject(&self) -> bool {
        match self.role {
            DocTagRole::Parameter | DocTagRole::Throws => true,
            DocTagRole::Returns | DocTagRole::Informational => false,
        }
    }

    /// The tags completion proposes after an `@`.
    pub fn proposed() -> impl Iterator<Item = &'static DocTag> {
        DOC_TAGS
            .iter()
            .filter(|tag| tag.spelling == DocTagSpelling::Canonical)
    }
}

/// Every doc tag, in the order completion lists them.
pub const DOC_TAGS: &[DocTag] = &[
    DocTag {
        name: "param",
        usage: "@param <name> <description>",
        role: DocTagRole::Parameter,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "return",
        usage: "@return <description>",
        role: DocTagRole::Returns,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "returns",
        usage: "@returns <description>",
        role: DocTagRole::Returns,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "throws",
        usage: "@throws <Type> <when>",
        role: DocTagRole::Throws,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "exception",
        usage: "@exception <Type> <when>",
        role: DocTagRole::Throws,
        spelling: DocTagSpelling::Alias,
    },
    DocTag {
        name: "deprecated",
        usage: "@deprecated <reason>",
        role: DocTagRole::Informational,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "since",
        usage: "@since <version>",
        role: DocTagRole::Informational,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "see",
        usage: "@see <reference>",
        role: DocTagRole::Informational,
        spelling: DocTagSpelling::Canonical,
    },
    DocTag {
        name: "example",
        usage: "@example",
        role: DocTagRole::Informational,
        spelling: DocTagSpelling::Canonical,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_named_finds_a_canonical_tag_and_an_alias() {
        assert_eq!(
            DocTag::named("param").map(|tag| tag.role),
            Some(DocTagRole::Parameter)
        );
        assert_eq!(
            DocTag::named("exception").map(|tag| tag.role),
            Some(DocTagRole::Throws)
        );
    }

    #[test]
    fn test_named_refuses_an_unknown_tag() {
        assert!(DocTag::named("nonsense").is_none());
    }

    #[test]
    fn test_proposed_lists_every_canonical_tag_and_no_alias() {
        let names: Vec<&str> = DocTag::proposed().map(|tag| tag.name).collect();
        assert_eq!(
            names,
            [
                "param",
                "return",
                "returns",
                "throws",
                "deprecated",
                "since",
                "see",
                "example"
            ]
        );
    }

    #[test]
    fn test_names_subject_holds_for_parameter_and_throws_only() {
        let naming: Vec<&str> = DOC_TAGS
            .iter()
            .filter(|tag| tag.names_subject())
            .map(|tag| tag.name)
            .collect();
        assert_eq!(naming, ["param", "throws", "exception"]);
    }

    #[test]
    fn test_names_are_unique() {
        for (at, tag) in DOC_TAGS.iter().enumerate() {
            assert!(
                DOC_TAGS[..at]
                    .iter()
                    .all(|earlier| earlier.name != tag.name),
                "duplicate doc tag `{}`",
                tag.name
            );
        }
    }
}
