//! Annotation declarations, their argument shapes, and the closed set of names
//! a declaration may carry — spelled once here, where the parser that reads
//! `@derive` and the sema passes that read the rest can both reach them.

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

/// `@derive(Eq, Ord, …)` — expanded by the parser
/// (`axle_parser::declarations::derive`) before any later pass sees the declaration.
pub const DERIVE: &str = "derive";

/// `@link_name("symbol")` — the exact symbol a native declaration binds to, in
/// place of the standard mangling.
pub const LINK_NAME: &str = "link_name";

/// `@target(os = …, arch = …)` — the port rule at declaration granularity.
pub const TARGET: &str = "target";

/// `@float(fast | strict | contract)` — the function's floating-point mode:
/// every IEEE-754 relaxation, none, or fma contraction alone (the default).
pub const FLOAT: &str = "float";

/// `@upsert("…")` — the part a container method plays in its own
/// lookup-then-update.
pub const UPSERT: &str = "upsert";

/// `@heat(cold)` — how often the function runs: rarely, so keep it out of
/// line and lay its call sites out as unlikely.
pub const HEAT: &str = "heat";

/// Every `@name` the compiler gives meaning to on a declaration, method or
/// field. Closed: sema refuses any other with E0011, since the HIR stores no
/// attribute a misspelling could land in.
pub const DECLARATION_ANNOTATIONS: &[&str] =
    &[TARGET, LINK_NAME, FLOAT, HEAT, UPSERT, PACKED, DERIVE];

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
