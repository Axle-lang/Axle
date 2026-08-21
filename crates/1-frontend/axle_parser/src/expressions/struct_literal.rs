//! Struct-literal parsing — `Name { field: value, x, ..base }`.
//!
//! Split out because deciding whether a `{` after an identifier opens a
//! literal or a block is a question of its own, and one that has grown three
//! answers: a `field:` colon, an all-shorthand list of identifiers, and a
//! `..base` in field position. Each is a way the braces can mean a literal,
//! and each has to stay narrow enough to leave a plain block alone.

use crate::error::ParseError;
use crate::parser::Parser;
use axle_ast::{Expression, ExpressionKind, FieldInit, Span};
use axle_lexer::Token;

impl Parser {
    /// Lookahead to distinguish a struct initialiser (`User { x: 1 }`)
    /// from an identifier that merely precedes a brace block — most
    /// importantly a `match` scrutinee (`match rl { 1 => … }`), where
    /// `rl` must stay a bare identifier and the `{` opens the arm list.
    ///
    /// The scan is bounded to the candidate `{…}` opened at the cursor:
    /// a `field:` colon at brace depth 1 before that brace closes marks
    /// a struct initialiser; a depth-1 `;` (a block statement) or the
    /// matching `}` closing with no such colon marks a plain block. The
    /// scan must NOT run past the matching brace — tokens after it
    /// belong to following statements (e.g. a later `let x : T`), and
    /// counting their colons would misread a block as a struct init.
    pub(super) fn is_struct_init_lookahead(&self) -> bool {
        let mut depth = 0;
        let mut i = self.pos();
        while i < self.token_count() {
            match self.token_at(i) {
                Token::LBrace => depth += 1,
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        // No `field:` colon anywhere inside. The braces may
                        // still be a literal written entirely in shorthand
                        // (`Vec3 { x, y, z }`), which carries no colon at all.
                        return self.is_field_shorthand_lookahead();
                    }
                }
                Token::Colon if depth == 1 => return true,
                // `..base` in a field position — right after the `{` or after
                // a `,`. Position is what distinguishes it from a range
                // expression inside a block (`{ a..b; }`), where the `..`
                // follows an operand instead.
                Token::DotDot
                    if depth == 1
                        && matches!(self.token_at(i - 1), Token::LBrace | Token::Comma) =>
                {
                    return true
                }
                Token::Semicolon if depth == 1 => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    /// Lookahead for an **all-shorthand** literal — `Vec3 { x, y, z }`, where
    /// every field takes its value from a binding of the same name and no
    /// colon is written.
    ///
    /// The recognised shape is deliberately the narrowest one that can mean
    /// nothing else: at least one field, and every token inside the braces is
    /// an identifier or a comma. That is what keeps a paren-less block body
    /// (`if ready { … }`, `while flag { … }`) out of it — a statement carries
    /// a `;`, a call carries parentheses, a match arm carries `=>`, and each
    /// of those is a token this scan refuses. A mixed literal
    /// (`P { x, y: 2 }`) is not this shape; it is caught by the colon rule in
    /// [`Self::is_struct_init_lookahead`] before the scan is reached.
    fn is_field_shorthand_lookahead(&self) -> bool {
        let mut i = self.pos() + 1; // past the `{`
        let mut fields = 0;
        // Alternating: an identifier is expected, then a comma, then again.
        let mut expect_ident = true;
        while i < self.token_count() {
            match self.token_at(i) {
                // A trailing comma leaves `expect_ident` set, and that is
                // fine: the alternation already refuses `{ , x }` and
                // `{ x,, y }`, so a non-zero count means a well-formed list.
                Token::RBrace => return fields > 0,
                Token::Identifier(_) if expect_ident => {
                    fields += 1;
                    expect_ident = false;
                }
                Token::Comma if !expect_ident => expect_ident = true,
                _ => return false,
            }
            i += 1;
        }
        false
    }

    /// Parse struct initialization — `Name { field: value, … }`, where a
    /// field may be written in **shorthand**: `Name { x, y }` is `Name { x: x,
    /// y: y }`, taking each value from the binding of the same name.
    ///
    /// The shorthand expands here, into the same [`FieldInit`] the long form
    /// produces, so nothing downstream distinguishes the two: an unknown name
    /// is the field-not-found diagnostic it already was, and an undefined
    /// binding is the undefined-variable one.
    pub(super) fn parse_struct_init(
        &mut self,
        name: String,
        start: Span,
    ) -> Result<Expression, ParseError> {
        self.expect(Token::LBrace)?;
        let mut fields = vec![];
        let mut spread = None;

        while !self.check(&Token::RBrace) {
            // `..base` — the value the fields this literal does not supply are
            // read from. It closes the list: anything after it would be a
            // field the base was already asked for.
            if self.match_token(&Token::DotDot) {
                spread = Some(Box::new(self.parse_expression()?));
                self.match_token(&Token::Comma);
                break;
            }
            let field_span = self.current_span();
            let field_name = self.expect_identifier()?;
            let value = if self.match_token(&Token::Colon) {
                self.parse_expression()?
            } else {
                self.make_expr(ExpressionKind::Identifier(field_name.clone()), field_span)
            };
            let span = self.current_span();
            fields.push(FieldInit {
                name: field_name,
                value,
                span,
            });
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        self.expect(Token::RBrace)?;
        Ok(self.make_expr(
            ExpressionKind::StructInit {
                name,
                name_span: start,
                fields,
                spread,
            },
            start,
        ))
    }
}
