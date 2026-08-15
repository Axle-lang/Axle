//! Annotation declarations and their argument shapes.

use crate::expression::Expression;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

/// `@checked` — the exception root declares itself a **checked** exception:
/// every function that may throw it must say so in its error set.
///
/// The spelling lives here because two crates read it — sema, and the stdlib
/// build that writes the verdict into `stdlib_meta.bin` — and a marker two
/// crates spell separately is a marker one of them can stop recognising.
pub const CHECKED: &str = "checked";

/// Whether `annotations` carries the bare marker `name` (`@name`, no
/// arguments). Arguments are ignored: a marker is present or it is not.
pub fn has_marker(annotations: &[Annotation], name: &str) -> bool {
    annotations.iter().any(|a| a.name == name)
}

/// `@resource` — the trait's implementers own something that must be released
/// before the binding holding it goes out of scope. The trait's own contract
/// method is the release, whatever it is called.
///
/// One marker rather than a known trait name: the compiler learns *which* trait
/// governs resource release from the declaration, and the method's name from
/// that trait's contract, so it knows neither of its own.
pub const RESOURCE: &str = "resource";

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    /// @GPU(backend="cuda")
    Named { name: String, value: Expression },
    /// @GPU("cuda")
    Positional(Expression),
}
