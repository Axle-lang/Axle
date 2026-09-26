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
//! | [`LINK`] | `function::link` | `HirFunction::link_name` |
//! | [`FLOAT`] | `function::axis` | `HirFunction::fp_mode` |
//! | [`HEAT`] | `function::axis` | `HirFunction::heat` |
//! | [`UPSERT`] | `function::upsert_role` | `HirFunction::upsert_role` |
//! | [`LAYOUT`] | `type_def::layout_decl` | the record's layout refuses padding |
//! | [`DERIVE`](axle_ast::DERIVE) | *(the parser, before sema starts)* | synthesised methods + trait conformance |
//!
//! # What happens to every other annotation
//!
//! It is refused: `passes::annotation_vocab` raises `E0011` on any `@name`
//! outside [`KNOWN`], suggesting the closest one. The HIR has no attribute
//! storage, so without this check a misspelling (`@fastmath`, `@packd`) would
//! compile to the default behaviour and read like an annotation that was honoured.
//!
//! # Axes
//!
//! [`FLOAT`], [`HEAT`] and [`LAYOUT`] are **axes**: each answers one question
//! with one value from a closed set (`@float(fast)`, `@heat(cold)`,
//! `@layout(packed)`), the words being the HIR enum's own ([`AnnotationValue`]).
//! A value written as a name of its own (`@fast`, `@cold`, `@packed`) is
//! refused like any unknown name, and the suggestion is the axis form that says
//! it — see [`suggest`].
//!
//! [`LINK`] is the other shape: optional **named fields** about one relation,
//! the declaration's binding to the world outside the program
//! (`@link(symbol = "write")`), validated by `function::link`.
//!
//! Loop hints (`@vectorize`, `@unroll`) are not in this family: the parser reads
//! them straight into the loop statement's AST node, never through `Annotation`.

use axle_common::edit_distance;
use axle_hir::{AnnotationValue, FpMode, Heat, RecordPacking};

/// The vocabulary, spelled once in `axle_ast` beside the [`Annotation`] type it
/// qualifies and re-exported here so this module stays the one place a reader
/// finds every name with its reader.
///
/// [`Annotation`]: axle_ast::Annotation
pub(crate) use axle_ast::{FLOAT, HEAT, LAYOUT, LINK, TARGET, UPSERT};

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

/// An axis annotation and the words its value may be.
struct Axis {
    name: &'static str,
    words: &'static [&'static str],
}

/// Every axis in [`KNOWN`], with the words of the HIR value it writes.
const AXES: &[Axis] = &[
    Axis {
        name: FLOAT,
        words: FpMode::WORDS,
    },
    Axis {
        name: HEAT,
        words: Heat::WORDS,
    },
    Axis {
        name: LAYOUT,
        words: RecordPacking::WORDS,
    },
];

/// What to suggest for an unrecognised name, written without its `@`, in order:
///
/// - the axis form when the name is one of an axis's values (`fast` →
///   `float(fast)`);
/// - the known name it extends with an `_…` suffix (`link_name` → `link`): a
///   detail of that annotation spelled as an annotation of its own;
/// - the closest [`KNOWN`] name, or `None` when none reads as the same typo
///   ([`edit_distance::closest`]).
pub(crate) fn suggest(name: &str) -> Option<String> {
    if let Some(axis) = AXES.iter().find(|axis| axis.words.contains(&name)) {
        return Some(format!("{}({name})", axis.name));
    }
    let extended = KNOWN.iter().find(|known| {
        name.strip_prefix(**known)
            .is_some_and(|rest| rest.starts_with('_'))
    });
    if let Some(known) = extended {
        return Some((*known).to_string());
    }
    edit_distance::closest(name, KNOWN.iter().copied()).map(str::to_string)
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
        assert_eq!(suggest("floatt").as_deref(), Some(FLOAT));
        assert_eq!(suggest("linkk").as_deref(), Some(LINK));
    }

    /// A value spelled as an annotation of its own is answered with the axis
    /// that carries it, whatever its distance to the axis's name.
    #[test]
    fn test_suggest_turns_an_axis_value_into_the_axis_form() {
        assert_eq!(suggest("fast").as_deref(), Some("float(fast)"));
        assert_eq!(suggest("strict").as_deref(), Some("float(strict)"));
        assert_eq!(suggest("cold").as_deref(), Some("heat(cold)"));
        assert_eq!(suggest("packed").as_deref(), Some("layout(packed)"));
    }

    /// A detail of a known annotation spelled as a name of its own points at
    /// the annotation that carries it.
    #[test]
    fn test_suggest_turns_a_suffixed_name_into_the_annotation_it_extends() {
        assert_eq!(suggest("link_name").as_deref(), Some(LINK));
        assert_eq!(suggest("linkname"), None);
    }

    #[test]
    fn test_axes_are_all_known_names() {
        for axis in AXES {
            assert!(
                is_known(axis.name),
                "`@{}` is an axis but not a known name",
                axis.name
            );
        }
    }

    #[test]
    fn test_suggest_returns_none_past_the_distance_threshold() {
        assert_eq!(suggest("completely_unrelated_word"), None);
    }

    /// `@hunt` is 2 edits from `@heat` — within the ceiling, but half the word.
    #[test]
    fn test_suggest_returns_none_when_the_edit_changes_half_a_short_name() {
        assert_eq!(suggest("hunt"), None);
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
