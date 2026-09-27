//! Why a written annotation was not taken — one variant per way it can fail
//! its [`super::Spec`], carrying what a diagnostic needs to say so.
//!
//! The engine refuses; the caller words it. Every variant carries the
//! position the annotation was written at, and the name as the registry
//! spells it once the name is known.

use super::registry::Suggestion;

/// One annotation the engine did not take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal<'a, P, S: 'static> {
    /// No annotation has this name.
    Unknown {
        name: &'a str,
        suggestion: Option<Suggestion>,
        at: P,
    },
    /// The annotation exists, but does not concern this site.
    Misplaced {
        name: &'static str,
        site: S,
        sites: &'static [S],
        at: P,
    },
    /// A marker written with arguments.
    UnexpectedArguments { name: &'static str, at: P },
    /// An axis written without one bare word.
    MissingWord {
        name: &'static str,
        words: &'static [&'static str],
        at: P,
    },
    /// An axis written with a word it does not have.
    UnknownWord {
        name: &'static str,
        written: &'a str,
        suggestion: Option<&'static str>,
        words: &'static [&'static str],
        at: P,
    },
    /// A second word on an axis that already has another on this site.
    ConflictingWords { name: &'static str, at: P },
    /// A second free annotation of a name written at most once per site.
    Repeated { name: &'static str, at: P },
    /// A field annotation that names no field.
    NoFields {
        name: &'static str,
        fields: &'static [&'static str],
        at: P,
    },
    /// A field annotation with a value written without its field name.
    PositionalField {
        name: &'static str,
        fields: &'static [&'static str],
        at: P,
    },
    /// A field the annotation does not have.
    UnknownField {
        name: &'static str,
        field: &'a str,
        suggestion: Option<&'static str>,
        fields: &'static [&'static str],
        at: P,
    },
    /// A field already written on this site.
    RepeatedField {
        name: &'static str,
        field: &'static str,
        fields: &'static [&'static str],
        at: P,
    },
    /// A field whose value is not a non-empty string.
    BadFieldValue {
        name: &'static str,
        field: &'static str,
        fields: &'static [&'static str],
        at: P,
    },
}
