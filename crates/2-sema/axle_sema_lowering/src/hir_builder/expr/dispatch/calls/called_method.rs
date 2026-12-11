//! [`CalledMethod`] — the `.method(args)` part of a method call as written.
//!
//! Carried by every method-call lowerer (instance, `?.`, static, trait-typed,
//! bound type parameter) so each takes the receiver and one value instead of
//! four loose positionals.

use axle_diagnostics::Span;

use axle_ast::expression::Expression as AstExpression;

/// The method name, the argument expressions and the two spans of one call.
#[derive(Clone, Copy)]
pub(crate) struct CalledMethod<'a> {
    pub(crate) method: &'a str,
    /// Span of the method identifier alone.
    pub(crate) method_span: Span,
    pub(crate) args: &'a [AstExpression],
    /// Span of the whole call.
    pub(crate) span: Span,
}
