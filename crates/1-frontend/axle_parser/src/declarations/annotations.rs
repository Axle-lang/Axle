//! Annotation parsing, and the refusal for a construct with nowhere to put one.

use axle_ast::declaration::{Annotation, AnnotationArg};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::{self, OrphanAnnotationSite};
use crate::parser::{Parser, Speculation};

impl Parser {
    /// Parse a single annotation argument: `key = value` (named) or `value` (positional).
    pub(crate) fn parse_annotation_arg(&mut self) -> Result<AnnotationArg, ParseError> {
        if let Token::Identifier(key) = &self.peek() {
            let key = key.clone();
            match self.with_speculation(|p| {
                p.advance();
                p.expect(Token::Assign)?;
                p.parse_expression()
            }) {
                Speculation::Fit(value) => return Ok(AnnotationArg::Named { name: key, value }),
                Speculation::Refused(e) => return Err(e),
                // Not a `key = value`: the positional reading re-parses the
                // same tokens, and reaches whatever the named one refused.
                Speculation::NoFit => {}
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
}

/// Refuse a non-empty `annotations` list before `site`, which has no slot to
/// carry it, at the first annotation's span — the text the author must move.
pub(crate) fn refuse_orphan_annotations(
    annotations: &[Annotation],
    site: OrphanAnnotationSite,
) -> Result<(), ParseError> {
    annotations.first().map_or(Ok(()), |a| {
        Err(ParseError::new(
            messages::annotation_has_no_destination(site),
            a.span,
        ))
    })
}
