//! An annotation as the source wrote it, in the engine's terms.
//!
//! The caller lowers its own syntax tree into these before resolving, keeping
//! only what the engine can judge: the name, each argument's optional field
//! name, and whether its value is a bare word, a string, or anything else. The
//! position `P` is the caller's, carried through to every refusal untouched.

/// An argument's value, as far as the engine distinguishes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Literal<'a> {
    /// A bare identifier — `fast` in `@float(fast)`.
    Word(&'a str),
    /// A string literal's contents — `write` in `@link(symbol = "write")`.
    Text(&'a str),
    /// Any other expression. No shape the engine checks accepts one.
    Other,
}

/// One argument: `value`, or `name = value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrittenArg<'a> {
    /// The field it is written for, when it is written `name = value`.
    pub name: Option<&'a str>,
    /// What it holds.
    pub value: Literal<'a>,
}

/// One `@<name>(…)` on one site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written<'a, P> {
    /// The name after `@`.
    pub name: &'a str,
    /// Its arguments, in source order.
    pub args: Vec<WrittenArg<'a>>,
    /// Where it was written.
    pub at: P,
}
