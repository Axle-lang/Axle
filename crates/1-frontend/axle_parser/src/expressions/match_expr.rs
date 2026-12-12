//! `match value { arms }` and `match type T { arms }` as expressions.
//!
//! The type form takes a bare type after `type` (no angle brackets):
//! `match type T { i32 => …, _ => unsupported "msg" }`.

use axle_ast::expression::{Expression, ExpressionKind, MatchTypeArm, MatchTypeBody};
use axle_ast::Span;

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    pub(super) fn parse_match_expr(&mut self) -> Result<Expression, ParseError> {
        let start = self.current_span();
        self.expect(Token::Match)?;
        // `match type T { … }` — a compile-time type switch over a bare
        // type (no angle brackets). `type` is the `TypeAlias` token; its
        // presence after `match` selects this form over the value `match`.
        if self.match_token(&Token::TypeAlias) {
            return self.parse_match_type_expr(start);
        }
        // No parenthesis is consumed here: `match (x) { … }` reaches the
        // group through the prefix parser, which clears the restriction on
        // its way in, so the head is always the unparenthesised case.
        let value = Box::new(self.parse_head_expression(false)?);
        self.expect(Token::LBrace)?;
        let arms = self.parse_match_arms(false)?;
        self.expect(Token::RBrace)?;

        Ok(self.make_expr(ExpressionKind::Match { value, arms }, start))
    }

    pub(crate) fn parse_match_type_expr(&mut self, start: Span) -> Result<Expression, ParseError> {
        let scrutinee = Box::new(self.parse_type()?);
        self.expect(Token::LBrace)?;
        let mut arms = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            let arm_span = self.current_span();
            let pattern = self.parse_type_pattern()?;
            self.expect_arm_arrow()?;
            let body = self.parse_match_type_body()?;
            arms.push(MatchTypeArm {
                pattern,
                body,
                span: arm_span,
            });
            self.match_token(&Token::Comma);
        }
        self.expect(Token::RBrace)?;
        Ok(self.make_expr(ExpressionKind::MatchType { scrutinee, arms }, start))
    }

    /// A `match type` arm body: `unsupported "msg"` (compile-time failure)
    /// or a value expression.
    fn parse_match_type_body(&mut self) -> Result<MatchTypeBody, ParseError> {
        if matches!(self.peek(), Token::Identifier(s) if s == "unsupported") {
            self.advance();
            if let Token::StringLiteral(msg) = self.peek().clone() {
                self.advance();
                return Ok(MatchTypeBody::Unsupported(msg));
            }
            return Err(self.error(messages::ERR_EXPECTED_MESSAGE_AFTER_UNSUPPORTED));
        }
        Ok(MatchTypeBody::Expr(Box::new(self.parse_expression()?)))
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::TypePattern;
    use axle_ast::expression::{Expression, ExpressionKind, MatchTypeBody};

    use axle_lexer::tokenize;

    use crate::Parser;

    fn parse_expr(src: &str) -> Result<Expression, ()> {
        let tokens = tokenize(src).expect("lex");
        let mut parser = Parser::new(tokens);
        parser.parse_expression().map_err(|_| ())
    }

    #[test]
    fn test_parse_match_type_concrete_and_wildcard_arms_each_captured() {
        let expr = parse_expr("match type i32 { i32 => 1, _ => 0 }").expect("parse");
        let ExpressionKind::MatchType { arms, .. } = expr.kind else {
            panic!("expected a MatchType expression");
        };
        assert_eq!(arms.len(), 2);
        assert!(
            matches!(arms[0].pattern, TypePattern::Type(_)),
            "the first arm matches a concrete type"
        );
        assert!(
            matches!(arms[1].pattern, TypePattern::Wildcard),
            "the `_` arm is a wildcard pattern"
        );
    }

    #[test]
    fn test_parse_match_type_unsupported_arm_captured() {
        let expr = parse_expr("match type i32 { i32 => unsupported \"no\", }").expect("parse");
        let ExpressionKind::MatchType { arms, .. } = expr.kind else {
            panic!("expected a MatchType expression");
        };
        assert_eq!(arms.len(), 1);
        assert!(matches!(arms[0].body, MatchTypeBody::Unsupported(_)));
    }

    #[test]
    fn test_parse_match_type_unsupported_without_message_is_error() {
        assert!(
            parse_expr("match type i32 { i32 => unsupported }").is_err(),
            "`unsupported` with no message string must be rejected"
        );
    }
}
