//! What an annotation is: its name, the sites it concerns, and the shape of the
//! value it takes — the schema [`super::resolve`] holds every written
//! annotation to.

/// The shape of an annotation's value: what the written arguments are checked
/// against, and what a reader gets back in a [`super::Resolved`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueShape {
    /// `@<name>` — no argument. Written twice it still states one fact, so a
    /// repeat is taken without a refusal.
    Marker,
    /// `@<name>(word)` — one bare word out of a closed set: an **axis**, one
    /// question answered by one value. Two different words on one site
    /// contradict each other; the same word twice says it twice.
    OneOf(&'static [&'static str]),
    /// `@<name>(field = "…", …)` — named fields out of a closed set, each a
    /// non-empty string, each written at most once across every annotation of
    /// that name on the site. Any field may be left out, but a list that names
    /// none states nothing and is refused.
    Fields(&'static [&'static str]),
    /// Arguments in a grammar of their own, decoded by the annotation's own
    /// reader. The engine answers for the name, the site, and whether it may
    /// be written more than once.
    Free(Repeat),
}

/// Whether a free annotation may be written more than once on one site.
///
/// The engine cannot compare two free values, so a second one is either a
/// continuation of the first or a question answered twice: `@derive(Eq)` then
/// `@derive(Hash)` lists more traits, while a second `@target(…)` would be a
/// predicate its reader never sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// Written at most once; a second is refused.
    Once,
    /// Each one adds to the others, and the reader reads them all.
    Accumulates,
}

/// One annotation the engine knows, over the caller's site type `S`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec<S: 'static> {
    /// The name written after `@`.
    pub name: &'static str,
    /// The sites the annotation concerns. Anywhere else it is refused: an
    /// annotation nothing reads there would compile as if it were absent.
    pub sites: &'static [S],
    /// The shape its value takes.
    pub value: ValueShape,
    /// One line for a reader of the source — an editor's completion, a
    /// generated reference.
    pub doc: &'static str,
}
