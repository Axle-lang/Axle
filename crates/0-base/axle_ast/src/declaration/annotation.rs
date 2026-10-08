//! Annotation declarations, their argument shapes, and the names a
//! declaration may carry — spelled once here, where the parser that reads
//! `@derive`, the tools that read bindings and sema can all reach them. Which
//! sites each concerns and what value it takes is sema's table
//! (`hir_builder::annotation`).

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

/// `@inline(always | never)` — fold the function into every caller, or keep it
/// out of line, whatever its size.
pub const INLINE: &str = "inline";

/// `@wait(parks)` — calling the native may park the calling task until
/// another task, or the kernel, releases it. Written by the stdlib only: sema
/// refuses it in a program, which ships no native to vouch for.
pub const WAIT: &str = "wait";

impl Annotation {
    /// The value written for the named argument `field` (`field = value`).
    pub fn field(&self, field: &str) -> Option<&Expression> {
        self.args.iter().find_map(|arg| match arg {
            AnnotationArg::Named { name, value } if name == field => Some(value),
            AnnotationArg::Named { .. } | AnnotationArg::Positional(_) => None,
        })
    }

    /// The text written for `field`, when it is a non-empty string literal.
    pub fn text_field(&self, field: &str) -> Option<&str> {
        match &self.field(field)?.kind {
            ExpressionKind::StringLiteral(text) if !text.is_empty() => Some(text),
            _ => None,
        }
    }
}

/// The symbol `@link(symbol = "…")` names, when `annotations` carries one
/// written as a non-empty string literal.
///
/// Shape only: a malformed `@link` answers `None` here, and sema is what
/// reports it. Tools that read bindings (`axle_internal_lint`) ask this rather
/// than decoding the annotation a second time. Every `@link` on the site is
/// read, as sema's engine reads the fields of every one of them.
pub fn link_symbol(annotations: &[Annotation]) -> Option<&str> {
    annotations
        .iter()
        .filter(|a| a.name == LINK)
        .find_map(|link| link.text_field(LINK_SYMBOL))
}

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    /// @GPU(backend="cuda")
    Named { name: String, value: Expression },
    /// @GPU("cuda")
    Positional(Expression),
}
