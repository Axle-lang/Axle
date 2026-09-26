//! Annotation declarations, their argument shapes, and the closed set of names
//! a declaration may carry — spelled once here, where the parser that reads
//! `@derive` and the sema passes that read the rest can both reach them.

use axle_diagnostics::Span;

use crate::expression::{Expression, ExpressionKind};

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

/// `@layout(packed)` — how a record's fields are arranged. `packed` refuses
/// padding: every field sits immediately after the previous one and the record
/// aligns to 1.
///
/// Only meaningful beside an `extern "<abi>"` marker, because padding is
/// only observable to something outside the program that is reading the
/// bytes. Sema rejects it anywhere else rather than accepting a promise
/// with no audience.
pub const LAYOUT: &str = "layout";

/// `@derive(Eq, Ord, …)` — expanded by the parser
/// (`axle_parser::declarations::derive`) before any later pass sees the declaration.
pub const DERIVE: &str = "derive";

/// `@link(field = …, …)` — how a declaration binds to the world outside the
/// program. Every field is optional and named; the closed set is
/// [`LINK_FIELDS`].
pub const LINK: &str = "link";

/// `@link(symbol = "…")` — the exact symbol a native declaration binds to, in
/// place of the standard mangling.
pub const LINK_SYMBOL: &str = "symbol";

/// Every field `@link` gives meaning to.
pub const LINK_FIELDS: &[&str] = &[LINK_SYMBOL];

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
pub const DECLARATION_ANNOTATIONS: &[&str] = &[TARGET, LINK, FLOAT, HEAT, LAYOUT, UPSERT, DERIVE];

impl Annotation {
    /// The value written for the named argument `field` (`field = value`).
    pub fn field(&self, field: &str) -> Option<&Expression> {
        self.args.iter().find_map(|arg| match arg {
            AnnotationArg::Named { name, value } if name == field => Some(value),
            AnnotationArg::Named { .. } | AnnotationArg::Positional(_) => None,
        })
    }
}

/// The symbol `@link(symbol = "…")` names, when `annotations` carries one
/// written as a non-empty string literal.
///
/// Shape only: a malformed `@link` answers `None` here, and sema is what
/// reports it. Tools that read bindings (`axle_internal_lint`) ask this rather
/// than decoding the annotation a second time.
pub fn link_symbol(annotations: &[Annotation]) -> Option<&str> {
    let link = annotations.iter().find(|a| a.name == LINK)?;
    match &link.field(LINK_SYMBOL)?.kind {
        ExpressionKind::StringLiteral(symbol) if !symbol.is_empty() => Some(symbol),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    /// @GPU(backend="cuda")
    Named { name: String, value: Expression },
    /// @GPU("cuda")
    Positional(Expression),
}
