//! The `@name` annotations a **declaration** may carry, and what becomes of
//! the ones that are not here.
//!
//! Pipeline role: the parser accepts any `@name(…)` and hangs it on the
//! declaration as an [`Annotation`](axle_ast::Annotation). Deciding what a name
//! *means* is sema's job, and this module is the list of names it decides
//! about. Each name is spelled once, in `axle_ast`, and re-exported here, so a
//! rename is a compile error rather than a silent no-op at one of the readers
//! (CONV-005 applied to the surface vocabulary).
//!
//! Who reads which:
//!
//! | name | read by | becomes |
//! |---|---|---|
//! | [`TARGET`] | `passes::target_filter` | the declaration survives this build, or is removed before any name is registered |
//! | [`LINK_NAME`] | `function::extract_link_name` | `HirFunction::link_name` |
//! | [`FAST`] / [`STRICT`] | `function::fp_mode` | `HirFunction::fp_mode` |
//! | [`UPSERT`] | `function::upsert_role` | `HirFunction::upsert_role` |
//! | [`PACKED`] | `type_def::layout_decl` | the record's layout refuses padding |
//! | [`DERIVE`](axle_ast::DERIVE) | *(the parser, before sema starts)* | synthesised methods + trait conformance |
//!
//! # What happens to every other annotation
//!
//! It is refused: `passes::annotation_vocab` raises `E0011` on any `@name`
//! outside [`KNOWN`], suggesting the closest one. The HIR has no attribute
//! storage, so without this check a misspelling (`@fastmath`, `@packd`) would
//! compile to the default behaviour and read like an annotation that was honoured.
//!
//! Loop hints (`@vectorize`, `@unroll`) are not in this family: the parser reads
//! them straight into the loop statement's AST node, never through `Annotation`.

use axle_common::edit_distance;

/// The vocabulary, spelled once in `axle_ast` beside the [`Annotation`] type it
/// qualifies and re-exported here so this module stays the one place a reader
/// finds every name with its reader.
///
/// [`Annotation`]: axle_ast::Annotation
pub(crate) use axle_ast::{FAST, LINK_NAME, PACKED, STRICT, TARGET, UPSERT};

/// Every `@name` this compiler gives meaning to on a declaration, method or
/// field — closed on purpose (see the module doc).
pub use axle_ast::DECLARATION_ANNOTATIONS as KNOWN;

/// Whether `name` is one of [`KNOWN`].
pub(crate) fn is_known(name: &str) -> bool {
    KNOWN.contains(&name)
}

/// [`KNOWN`] as `@a, @b, …` for a diagnostic's hint, so the list a user reads
/// cannot drift from the one checked.
pub(crate) fn known_list() -> String {
    KNOWN
        .iter()
        .map(|name| format!("@{name}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The closest [`KNOWN`] name to an unrecognised one, or `None` when none
/// reads as the same typo ([`edit_distance::closest`]).
pub(crate) fn suggest(name: &str) -> Option<&'static str> {
    edit_distance::closest(name, KNOWN.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_known_rejects_an_unrecognised_name() {
        assert!(!is_known("fastmath"));
    }

    #[test]
    fn test_suggest_finds_the_one_character_typo() {
        assert_eq!(suggest("fastt"), Some(FAST));
        assert_eq!(suggest("packd"), Some(PACKED));
    }

    #[test]
    fn test_suggest_returns_none_past_the_distance_threshold() {
        assert_eq!(suggest("completely_unrelated_word"), None);
    }

    /// `@test` is 2 edits from `@fast` — within the ceiling, but half the word.
    #[test]
    fn test_suggest_returns_none_when_the_edit_changes_half_a_short_name() {
        assert_eq!(suggest("test"), None);
    }

    #[test]
    fn test_known_list_names_every_vocabulary_entry() {
        let list = known_list();
        for &name in KNOWN {
            assert!(
                list.contains(&format!("@{name}")),
                "`{list}` must mention `@{name}`"
            );
        }
    }
}
