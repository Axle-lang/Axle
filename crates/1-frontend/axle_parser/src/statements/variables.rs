//! Variable declaration parsing.
//!
//! Handles both:
//! - Official syntax: `[const|shared|volatile] name [: type] [= value]`
//! - TypeScript-like shorthand: `let name [: type] [= value]`

use axle_ast::{DestructureBinding, DestructureDecl, Mutability, Span, VariableDecl};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::parser::Parser;

/// Variable declaration modifiers parsed from keyword tokens.
/// Self-documenting alternative to (bool, bool, bool, bool) tuples.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VariableModifiers {
    pub(crate) is_const: bool,
    pub(crate) is_shared: bool,
    pub(crate) is_volatile: bool,
}

impl Parser {
    /// Parse variable modifiers: const, shared, volatile keywords.
    /// Note: atomic is not a keyword; atomic<T> is a type wrapper.
    pub(crate) fn parse_variable_modifiers(&mut self) -> VariableModifiers {
        let is_const = self.match_token(&Token::Const);
        let is_shared = self.match_token(&Token::Shared);
        let is_volatile = self.match_token(&Token::Volatile);
        VariableModifiers {
            is_const,
            is_shared,
            is_volatile,
        }
    }

    /// Parse `let name [: type] [= value]` mutable variable declaration.
    /// `let x = value` declares a mutable variable. Use `const x = value` for immutable.
    pub(crate) fn parse_let_decl(&mut self, start: Span) -> Result<VariableDecl, ParseError> {
        // A `let` binding is always mutable; `const` (handled elsewhere) is
        // the immutable form. There is no `let mut` — `mut` is only a
        // parameter-ownership prefix (mutable borrow), so a `mut` here is not
        // an identifier and fails the parse below.
        let name = self.expect_identifier()?;

        // Type annotation is optional; can be inferred from initializer
        let var_type = if self.match_token(&Token::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };

        let initializer = if self.match_token(&Token::Assign) {
            Some(self.parse_expression()?)
        } else {
            None
        };

        Ok(VariableDecl {
            name,
            var_type,
            initializer,
            mutability: Mutability::Mutable, // `let` = mutable; `const` = immutable

            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: start,
        })
    }

    /// Parse variable declaration (official syntax)
    /// Handles: [const|shared|volatile] name [: type] [= value]
    /// Returns the VariableDecl without consuming optional semicolon.
    pub(crate) fn parse_variable_decl_inner(&mut self) -> Result<VariableDecl, ParseError> {
        let start = self.current_span();

        // Handle TypeScript-like "let" keyword shorthand
        if self.match_token(&Token::Let) {
            return self.parse_let_decl(start);
        }

        // Parse optional modifiers (const, shared, volatile)
        let mods = self.parse_variable_modifiers();

        // Official syntax: "name : type" or "name" with inferred type
        let name = self.expect_identifier()?;

        // Type annotation is optional in new syntax
        let var_type = if self.match_token(&Token::Colon) {
            let ty = self.parse_type()?;
            // Handle C-style array declaration: int name[] or int name[size]
            Some(self.parse_array_suffix(ty)?)
        } else {
            None // Type will be inferred from initializer
        };

        // Parse optional initializer
        let initializer = if self.match_token(&Token::Assign) {
            Some(self.parse_expression()?)
        } else {
            None
        };

        // Determine mutability: const = immutable, otherwise mutable
        let mutability = if mods.is_const {
            Mutability::Const
        } else {
            Mutability::Mutable
        };

        Ok(VariableDecl {
            name,
            var_type,
            initializer,
            mutability,
            is_shared: mods.is_shared,
            is_atomic: false, // atomic<T> is a type wrapper, not a modifier keyword
            is_volatile: mods.is_volatile,
            span: start,
        })
    }

    /// `true` when the cursor is on `let (` or `const (` — a
    /// destructuring binding rather than a single name.
    ///
    /// Two tokens of lookahead settle it with no ambiguity to resolve: a
    /// declaration's next token is the name it binds, and `(` is not a
    /// name. Deciding here rather than inside the declaration parser is
    /// what keeps the two forms from sharing a recovery path — a
    /// half-parsed `let (a, ` must not fall back to "a variable called
    /// `(`".
    pub(crate) fn at_destructuring_binding(&self) -> bool {
        matches!(self.peek(), Token::Let | Token::Const)
            && matches!(self.peek_ahead(1), Token::LParen)
    }

    /// Parse `let (a, b) = expr;` — one initialiser, several names.
    ///
    /// The initialiser is mandatory and the type annotations are absent,
    /// both by construction: there is nothing to take apart without a
    /// value, and each name's type is the element's. Saying so here means
    /// sema never receives a destructuring binding it has to reject for
    /// missing either.
    pub(crate) fn parse_destructuring_decl(&mut self) -> Result<DestructureDecl, ParseError> {
        let start = self.current_span();
        let is_const = matches!(self.peek(), Token::Const);
        self.advance();
        self.expect(Token::LParen)?;

        let mut bindings = Vec::new();
        loop {
            let span = self.current_span();
            let name = self.expect_identifier()?;
            bindings.push(DestructureBinding { name, span });
            if !self.match_token(&Token::Comma) {
                break;
            }
            // `let (a, b,) = t;` — a trailing comma is allowed, as it is
            // everywhere else a list is written.
            if matches!(self.peek(), Token::RParen) {
                break;
            }
        }
        self.expect(Token::RParen)?;
        self.expect(Token::Assign)?;
        let initializer = self.parse_expression()?;
        self.expect_semicolon_recovering();

        Ok(DestructureDecl {
            bindings,
            initializer,
            mutability: if is_const {
                Mutability::Const
            } else {
                Mutability::Mutable
            },
            span: start.merge(self.previous_span()),
        })
    }

    /// Parse a statement- / top-level variable declaration. The
    /// terminating `;` is mandatory (the language has no ASI); a
    /// `for`-header initialiser uses [`Self::parse_variable_decl_inner`]
    /// directly, since its own `;` separates the clauses.
    pub fn parse_variable_decl(&mut self) -> Result<VariableDecl, ParseError> {
        let decl = self.parse_variable_decl_inner()?;
        self.expect_semicolon_recovering();
        Ok(decl)
    }
}
