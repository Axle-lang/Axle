//! `@link(symbol = "…")` → `HirFunction::link_name`.
//!
//! `@link` gathers what binds a declaration to the world outside the program,
//! one optional named field per fact ([`LINK_FIELDS`]). `symbol` overrides the
//! standard mangling, so an `extern "C" fn` carrying
//! `@link(symbol = "malloc")` is declared `@malloc` instead of an
//! `__axle_stdlib_*` name.
//!
//! Anything the annotation does not say plainly is **reported**: a field it
//! does not have (E0011, the closest one suggested), a positional argument, a
//! field written twice, a symbol that is not a non-empty string, a `@link` that
//! names nothing (E0001). The author asked for a specific binding, and a
//! silent fallback to mangling is an undefined symbol at link time, or the
//! wrong one bound.

use axle_ast::declaration::{Annotation, AnnotationArg};
use axle_ast::{ExpressionKind, LINK_FIELDS, LINK_SYMBOL};
use axle_common::edit_distance;

use crate::error::SemanticError;
use crate::hir_builder::annotation::LINK;
use crate::hir_builder::ctx::LowerCtx;

/// The symbol the declaration's `@link` names, or `None` when it names none —
/// absent, or reported.
pub(super) fn resolve_link_symbol(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
) -> Option<String> {
    let mut symbol = None;
    for link in annotations.iter().filter(|a| a.name == LINK) {
        if link.args.is_empty() {
            ctx.err(SemanticError::malformed_link(link.span));
        }
        let mut seen: Vec<&str> = Vec::new();
        for arg in &link.args {
            let AnnotationArg::Named { name, value } = arg else {
                ctx.err(SemanticError::malformed_link(link.span));
                continue;
            };
            if !LINK_FIELDS.contains(&name.as_str()) {
                let suggestion = edit_distance::closest(name, LINK_FIELDS.iter().copied());
                ctx.err(SemanticError::unknown_link_field(
                    name,
                    suggestion,
                    LINK_FIELDS,
                    link.span,
                ));
                continue;
            }
            if seen.contains(&name.as_str()) {
                ctx.err(SemanticError::malformed_link(link.span));
                continue;
            }
            seen.push(name);
            match &value.kind {
                ExpressionKind::StringLiteral(s) if name == LINK_SYMBOL && !s.is_empty() => {
                    symbol = Some(s.clone());
                }
                _ => ctx.err(SemanticError::malformed_link(link.span)),
            }
        }
    }
    symbol
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::Expression;
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use super::*;
    use crate::error::ErrorCode;

    fn link(args: Vec<AnnotationArg>) -> Annotation {
        Annotation {
            name: LINK.into(),
            args,
            span: Span::dummy(),
        }
    }

    fn expr(kind: ExpressionKind) -> Expression {
        Expression::new(kind, Span::dummy(), NodeId::new(0))
    }

    fn field(name: &str, kind: ExpressionKind) -> AnnotationArg {
        AnnotationArg::Named {
            name: name.into(),
            value: expr(kind),
        }
    }

    fn symbol(s: &str) -> AnnotationArg {
        field(LINK_SYMBOL, ExpressionKind::StringLiteral(s.into()))
    }

    /// The symbol resolved and the codes reported for `annotations`.
    fn resolve(annotations: &[Annotation]) -> (Option<String>, Vec<ErrorCode>) {
        let mut ctx = LowerCtx::new();
        let symbol = resolve_link_symbol(&mut ctx, annotations);
        (
            symbol,
            ctx.take_errors().into_iter().map(|e| e.code).collect(),
        )
    }

    #[test]
    fn test_resolve_link_symbol_absent_is_none_without_error() {
        assert_eq!(resolve(&[]), (None, vec![]));
    }

    #[test]
    fn test_resolve_link_symbol_named_symbol_resolves() {
        let (symbol, errors) = resolve(&[link(vec![symbol("malloc")])]);
        assert_eq!(symbol.as_deref(), Some("malloc"));
        assert!(errors.is_empty());
    }

    #[test]
    fn test_resolve_link_symbol_empty_link_is_e0001() {
        assert_eq!(resolve(&[link(vec![])]), (None, vec![ErrorCode::E0001]));
    }

    /// One spelling: the field is named, never positional.
    #[test]
    fn test_resolve_link_symbol_positional_argument_is_e0001() {
        let positional =
            AnnotationArg::Positional(expr(ExpressionKind::StringLiteral("malloc".into())));
        assert_eq!(
            resolve(&[link(vec![positional])]),
            (None, vec![ErrorCode::E0001])
        );
    }

    #[test]
    fn test_resolve_link_symbol_unknown_field_is_e0011() {
        let typo = field("symbl", ExpressionKind::StringLiteral("malloc".into()));
        assert_eq!(resolve(&[link(vec![typo])]), (None, vec![ErrorCode::E0011]));
    }

    #[test]
    fn test_resolve_link_symbol_non_string_or_empty_symbol_is_e0001() {
        let number = field(LINK_SYMBOL, ExpressionKind::IntLiteral(7));
        assert_eq!(
            resolve(&[link(vec![number])]),
            (None, vec![ErrorCode::E0001])
        );
        assert_eq!(
            resolve(&[link(vec![symbol("")])]),
            (None, vec![ErrorCode::E0001])
        );
    }

    #[test]
    fn test_resolve_link_symbol_field_written_twice_is_e0001() {
        let (symbol, errors) = resolve(&[link(vec![symbol("read"), symbol("write")])]);
        assert_eq!(symbol.as_deref(), Some("read"));
        assert_eq!(errors, vec![ErrorCode::E0001]);
    }
}
