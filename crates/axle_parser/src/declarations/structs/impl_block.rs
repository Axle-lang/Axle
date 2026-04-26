//! `impl TypeName { methods }` blocks.

use crate::error::ParseError;
use crate::messages::ERR_EXPECTED_FUNCTION_IN_IMPL;
use crate::parser::Parser;
use axle_ast::{DeclarationKind, ImplBlockDecl};
use axle_lexer::Token;

impl Parser {
    pub(crate) fn parse_impl_block(&mut self) -> Result<DeclarationKind, ParseError> {
        let start = self.current_span();
        self.expect(Token::Impl)?;
        let type_name = self.expect_identifier()?;
        self.expect(Token::LBrace)?;

        let mut methods = vec![];
        while !self.check(&Token::RBrace) && !self.is_at_end() {
            // Parse method declarations
            // Support both fn-style and type-first style methods
            let method = if self.check(&Token::Fn) {
                self.parse_fn_function_decl(false)?
            } else if Self::is_type_token(&self.peek())
                || matches!(self.peek(), Token::Identifier(_))
            {
                self.parse_function_decl(false)?
            } else {
                return Err(self.error(ERR_EXPECTED_FUNCTION_IN_IMPL));
            };

            if let DeclarationKind::Function(func_decl) = method {
                methods.push(func_decl);
            } else {
                return Err(self.error(ERR_EXPECTED_FUNCTION_IN_IMPL));
            }
        }

        self.expect(Token::RBrace)?;

        Ok(DeclarationKind::ImplBlock(ImplBlockDecl {
            type_name,
            methods,
            span: start.merge(self.previous_span()),
        }))
    }
}
