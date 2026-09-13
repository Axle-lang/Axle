//! Annotation declarations and their argument shapes.

use axle_diagnostics::Span;

use crate::expression::Expression;

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

/// `@packed` — the record refuses padding: every field sits immediately
/// after the previous one and the record aligns to 1.
///
/// Only meaningful beside an `extern "<abi>"` marker, because padding is
/// only observable to something outside the program that is reading the
/// bytes. Sema rejects it anywhere else rather than accepting a promise
/// with no audience.
pub const PACKED: &str = "packed";

/// Whether `annotations` carries the bare marker `name` (`@name`, no
/// arguments). Arguments are ignored: a marker is present or it is not.
pub fn has_marker(annotations: &[Annotation], name: &str) -> bool {
    annotations.iter().any(|a| a.name == name)
}

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    /// @GPU(backend="cuda")
    Named { name: String, value: Expression },
    /// @GPU("cuda")
    Positional(Expression),
}
