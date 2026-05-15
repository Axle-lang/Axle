//! Function, parameter, and exception parsing.

use crate::error::ParseError;
use crate::messages::ERR_WHERE_CLAUSES_UNIMPLEMENTED;
use crate::messages::HINT_WHERE_CLAUSES;
use crate::parser::Parser;
use axle_ast::{AxleType, DeclarationKind, FunctionDecl, OwnershipKind, Parameter};
use axle_lexer::Token;

/// Already-parsed signature pieces that `build_function_decl` finishes
/// into a `FunctionDecl`. Grouped to keep the finisher's arity sane.
pub(crate) struct FunctionHeader {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub generic_params: Vec<axle_ast::GenericParam>,
    pub is_async: bool,
    pub is_native: bool,
    pub is_static: bool,
}

impl Parser {
    /// Parse function body after signature.
    /// Shared finisher handles: throws, where-clause check, body parsing, FunctionDecl construction.
    pub(crate) fn build_function_decl(
        &mut self,
        header: FunctionHeader,
        check_where: bool,
    ) -> Result<DeclarationKind, ParseError> {
        let throws = if self.match_token(&Token::Throws) {
            self.parse_exception_list()?
        } else {
            vec![]
        };

        if check_where {
            if let Token::Identifier(w) = self.peek() {
                if w == "where" {
                    return Err(
                        self.error_hint(ERR_WHERE_CLAUSES_UNIMPLEMENTED, HINT_WHERE_CLAUSES)
                    );
                }
            }
        }

        let body = if header.is_native {
            // Native functions have empty bodies and are terminated with semicolon
            self.expect(Token::Semicolon)?;
            axle_ast::Block::empty(self.current_span())
        } else {
            self.parse_block()?
        };

        Ok(DeclarationKind::Function(FunctionDecl {
            name: header.name,
            params: header.params,
            return_type: header.return_type,
            body,
            throws,
            is_synchronized: false,
            is_async: header.is_async,
            is_native: header.is_native,
            is_static: header.is_static,
            generic_params: header.generic_params,
        }))
    }

    /// Example: fn add(a: i32, b: i32) : i32 { return a + b; }
    /// Or: native fn exists() : bool;
    pub(crate) fn parse_fn_function_decl(
        &mut self,
        is_async: bool,
    ) -> Result<DeclarationKind, ParseError> {
        self.parse_fn_function_decl_with_static(is_async, false)
    }

    /// Like `parse_fn_function_decl` but lets the caller pass through
    /// an `is_static` flag pre-consumed in the class member loop.
    pub(crate) fn parse_fn_function_decl_with_static(
        &mut self,
        is_async: bool,
        is_static: bool,
    ) -> Result<DeclarationKind, ParseError> {
        let is_native = self.match_token(&Token::Native);
        self.expect(Token::Fn)?;
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        // Return type is optional; if no colon or arrow, default to void
        let return_type = if self.match_token(&Token::Colon) || self.match_token(&Token::Arrow) {
            self.parse_type()?
        } else {
            AxleType::Void
        };

        self.build_function_decl(
            FunctionHeader {
                name,
                params,
                return_type,
                generic_params,
                is_async,
                is_native,
                is_static,
            },
            false,
        )
    }

    /// Parse function declaration with type-first syntax.
    pub(crate) fn parse_function_decl(
        &mut self,
        is_async: bool,
    ) -> Result<DeclarationKind, ParseError> {
        self.parse_function_decl_with_static(is_async, false)
    }

    /// Like `parse_function_decl` but takes the pre-consumed `is_static`.
    pub(crate) fn parse_function_decl_with_static(
        &mut self,
        is_async: bool,
        is_static: bool,
    ) -> Result<DeclarationKind, ParseError> {
        // Type-first syntax: returnType name(params) [used for variables, class methods]
        // Native not supported in type-first syntax; use "fn" syntax for native functions
        let return_type = self.parse_type()?;
        let name = self.expect_identifier()?;
        let generic_params = self.maybe_parse_generic_params()?;

        self.expect(Token::LParen)?;
        let params = self.parse_parameter_list()?;
        self.expect(Token::RParen)?;

        self.build_function_decl(
            FunctionHeader {
                name,
                params,
                return_type,
                generic_params,
                is_async,
                is_native: false,
                is_static,
            },
            true,
        )
    }

    /// Consume a leading `@noalias` annotation on a parameter, if
    /// present, and return whether it was found. Pulled out so the
    /// outer parameter loop stays a sequence of named steps —
    /// further per-param annotations can land here without growing
    /// the loop body.
    fn match_param_noalias_annotation(&mut self) -> bool {
        if !self.check(&Token::At) {
            return false;
        }
        let Token::Identifier(name) = self.peek_ahead(1) else {
            return false;
        };
        if name != "noalias" {
            return false;
        }
        self.advance(); // `@`
        self.advance(); // `noalias`
        true
    }

    /// Parse parameter list
    pub(crate) fn parse_parameter_list(&mut self) -> Result<Vec<Parameter>, ParseError> {
        let mut params = vec![];

        if !self.check(&Token::RParen) {
            loop {
                let param_start = self.current_span();

                // Optional `@noalias` annotation precedes the param
                // name. Promises LLVM the pointer doesn't alias other
                // params — the same invariant C's `restrict` enables.
                let noalias = self.match_param_noalias_annotation();

                // Official syntax: "name : type" or "name : ownership<type>"
                let name = self.expect_identifier()?;
                self.expect(Token::Colon)?;
                let (ownership, param_type) = self.parse_ownership_and_type()?;

                params.push(Parameter {
                    name,
                    param_type,
                    ownership,
                    span: param_start,
                    noalias,
                });

                if !self.match_token(&Token::Comma) {
                    break;
                }
            }
        }

        Ok(params)
    }

    /// Parse ownership qualifier and type: mut<T>, own<T>, shared<T>, or plain type
    /// Returns (OwnershipKind, InnerType)
    pub(crate) fn parse_ownership_and_type(
        &mut self,
    ) -> Result<(OwnershipKind, AxleType), ParseError> {
        // Check if the next token is an ownership qualifier (mut, own, shared) followed by <
        let is_ownership_qualifier = matches!(self.peek_ahead(1), Token::Less);

        let ownership = match self.peek() {
            Token::Mut if is_ownership_qualifier => {
                self.advance(); // consume 'mut'
                self.advance(); // consume '<'
                OwnershipKind::Mutable
            }
            Token::Own if is_ownership_qualifier => {
                self.advance(); // consume 'own'
                self.advance(); // consume '<'
                OwnershipKind::Owned
            }
            Token::Shared if is_ownership_qualifier => {
                self.advance(); // consume 'shared'
                self.advance(); // consume '<'
                OwnershipKind::Shared
            }
            _ => return Ok((OwnershipKind::Borrowed, self.parse_type()?)),
        };

        // Parse the inner type
        let inner_type = self.parse_type()?;
        self.expect(Token::Greater)?;
        Ok((ownership, inner_type))
    }

    /// Parse exception list (for throws)
    pub(crate) fn parse_exception_list(&mut self) -> Result<Vec<AxleType>, ParseError> {
        let mut exceptions = vec![];

        loop {
            exceptions.push(self.parse_type()?);
            if !self.match_token(&Token::Comma) {
                break;
            }
        }

        Ok(exceptions)
    }
}
