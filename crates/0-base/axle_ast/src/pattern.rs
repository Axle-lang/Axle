use crate::expression::Expression;

/// Patterns for match expressions.
/// NOTE: Does not derive PartialEq because Pattern::Literal holds Expression,
/// which contains f64 (not PartialEq). To enable PartialEq, wrap f64 in a
/// newtype that implements PartialEq (e.g., ordered-float crate).
#[derive(Debug, Clone)]
pub enum Pattern {
    /// Ok(value) or Err(error)
    Variant { name: String, bindings: Vec<String> },

    /// Literal: 42, "hello", true
    Literal(Expression),

    /// Variable binding: x (matches all, binds to x)
    Binding(String),

    /// Wildcard: _ (matches all, no binding)
    Wildcard,

    /// Or-pattern: Pat1 | Pat2
    Or(Vec<Pattern>),

    /// Range pattern: 1..=10 (inclusive) or 1..10 (exclusive)
    Range {
        start: Expression,
        end: Expression,
        inclusive: bool,
    },

    /// Struct / class destructuring pattern: `Point { x: 0, y: _ }`.
    /// Each field carries its name (resolved at sema time to a
    /// layout index) and a sub-pattern. A subset of the fields may
    /// be listed; missing fields don't constrain the match (implicit
    /// wildcard). A field's sub-pattern may bind (`Point { x: a }`).
    Struct {
        name: String,
        fields: Vec<(String, Pattern)>,
    },
}

/// Patterns for for-in and for-of loops.
#[derive(Debug, Clone)]
pub enum ForPattern {
    /// for item in array, for index of array
    Identifier(String),

    /// for [key, value] of entries, for [x, y, z] in array
    /// Destructured pattern: list of identifiers to bind
    Destructure(Vec<String>),
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;
    use axle_diagnostics::Span;

    use super::*;
    use crate::expression::ExpressionKind;

    #[test]
    fn test_pattern_binding() {
        let pattern = Pattern::Binding("x".to_string());
        assert!(matches!(pattern, Pattern::Binding(_)));
    }

    #[test]
    fn test_pattern_wildcard() {
        let pattern = Pattern::Wildcard;
        assert!(matches!(pattern, Pattern::Wildcard));
    }

    #[test]
    fn test_pattern_variant() {
        let pattern = Pattern::Variant {
            name: "Some".to_string(),
            bindings: vec!["value".to_string()],
        };
        assert!(matches!(pattern, Pattern::Variant { .. }));
    }

    #[test]
    fn test_pattern_literal() {
        let expr = Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        );
        let pattern = Pattern::Literal(expr);
        assert!(matches!(pattern, Pattern::Literal(_)));
    }

    #[test]
    fn test_for_pattern_identifier() {
        let pattern = ForPattern::Identifier("item".to_string());
        assert!(matches!(pattern, ForPattern::Identifier(ref s) if s == "item"));
    }

    #[test]
    fn test_for_pattern_destructure() {
        let pattern = ForPattern::Destructure(vec!["key".to_string(), "value".to_string()]);
        assert!(matches!(pattern, ForPattern::Destructure(ref v) if v.len() == 2));
    }
}
