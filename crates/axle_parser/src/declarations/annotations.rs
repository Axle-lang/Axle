//! Annotation parsing.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::Token;
use axle_ast::{Annotation, AnnotationArg};

impl Parser {
    /// Parse a single annotation argument: `key = value` (named) or `value` (positional).
    pub(crate) fn parse_annotation_arg(&mut self) -> Result<AnnotationArg, ParseError> {
        if let Token::Identifier(key) = &self.peek() {
            let key = key.clone();
            let saved_pos = self.pos();
            self.advance();
            if self.check(&Token::Assign) {
                self.advance();
                let value = self.parse_expression()?;
                Ok(AnnotationArg::Named { name: key, value })
            } else {
                // Not a named arg, backtrack and parse as positional
                self.set_pos(saved_pos);
                let value = self.parse_expression()?;
                Ok(AnnotationArg::Positional(value))
            }
        } else {
            let value = self.parse_expression()?;
            Ok(AnnotationArg::Positional(value))
        }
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
}
