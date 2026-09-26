//! Annotation parsing, and the refusal for a construct with nowhere to put one.

use axle_ast::{Annotation, AnnotationArg};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

impl Parser {
    /// Parse a single annotation argument: `key = value` (named) or `value` (positional).
    pub(crate) fn parse_annotation_arg(&mut self) -> Result<AnnotationArg, ParseError> {
        if let Token::Identifier(key) = &self.peek() {
            let key = key.clone();
            if let Ok(value) = self.with_speculation(|p| {
                p.advance();
                p.expect(Token::Assign)?;
                p.parse_expression()
            }) {
                return Ok(AnnotationArg::Named { name: key, value });
            }
        }
        Ok(AnnotationArg::Positional(self.parse_expression()?))
    }

    /// Parse annotations: `@Name` or `@Name(args, ...)` repeated.
    pub(crate) fn parse_annotations(&mut self) -> Result<Vec<Annotation>, ParseError> {
        let mut annotations = vec![];

        while self.check(&Token::At) {
            self.advance();
            let start = self.current_span();
            let name = self.expect_identifier()?;

            let args = if self.match_token(&Token::LParen) {
                let mut annotation_args = vec![];
                if !self.check(&Token::RParen) {
                    loop {
                        annotation_args.push(self.parse_annotation_arg()?);
                        if !self.match_token(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.expect(Token::RParen)?;
                annotation_args
            } else {
                vec![]
            };

            annotations.push(Annotation {
                name,
                args,
                span: start,
            });
        }

        Ok(annotations)
    }

    /// Refuse a non-empty `annotations` list on a construct with no slot to
    /// carry it, at the first annotation's span — the text the author must move.
    pub(crate) fn refuse_orphan_annotations(
        &self,
        annotations: &[Annotation],
        what: &str,
    ) -> Result<(), ParseError> {
        match annotations.first() {
            Some(a) => Err(ParseError::new(
                messages::annotation_has_no_destination(what),
                a.span,
            )),
            None => Ok(()),
        }
    }
}
