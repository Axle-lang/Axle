//! Variable declaration parsing — one binding form, one constant form.
//!
//! A binding is `let [mut] name [: type] [= value]`: `let` alone is immutable,
//! `let mut` is writable. A file-scope constant is `const name [: type] =
//! value`. Both are parsed here because they share a shape; the site decides
//! which one a declaration may be, and each is refused at the other's site by
//! name rather than left to read as an expression — `x : i32 = 0;` and
//! `Tile t = …;` both parse as *something*, and the diagnostic would then
//! point at the wrong thing.

use axle_ast::{DestructureBinding, DestructureDecl, Mutability, VariableDecl};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::ERR_DECLARATION_NEEDS_KEYWORD;
use crate::parser::Parser;

/// Which declaration site a variable declaration is being parsed at.
///
/// The two differ in which keywords they accept, not in what they build: a
/// binding is `let [mut]`, and a file-scope item additionally takes `const`.
/// That extra spelling is the one a constant is written with — at file scope a
/// `let` and a `const` are the same immutable global, neither carrying runtime
/// storage — and it is refused inside a body, where `const` would read as a
/// promise the language no longer keeps by that word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarDeclSite {
    /// A binding in a function body, or in a `for` header.
    Binding,
    /// A file-scope item.
    FileScope,
}

impl Parser {
    /// Parse a variable declaration in the site's form.
    ///
    /// The terminating `;` is consumed by [`Self::parse_variable_decl`]; a
    /// `for`-header initialiser calls this directly, since its own `;`
    /// separates clauses.
    pub(crate) fn parse_variable_decl_inner(
        &mut self,
        site: VarDeclSite,
    ) -> Result<VariableDecl, ParseError> {
        let start = self.current_span();

        let mutability = match site {
            VarDeclSite::Binding => {
                if !self.match_token(&Token::Let) {
                    return Err(self.error(ERR_DECLARATION_NEEDS_KEYWORD));
                }
                self.binding_mutability()
            }
            VarDeclSite::FileScope => {
                if self.match_token(&Token::Const) {
                    Mutability::Immutable
                } else if self.match_token(&Token::Let) {
                    self.binding_mutability()
                } else {
                    return Err(self.error(ERR_DECLARATION_NEEDS_KEYWORD));
                }
            }
        };

        let name = self.expect_identifier()?;

        // The type is optional; it is inferred from the initialiser when absent.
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
            mutability,
            span: start,
        })
    }

    /// `true` when the cursor is on `let (` or `let mut (` — a destructuring
    /// binding rather than a single name.
    ///
    /// Three tokens of lookahead settle it with no ambiguity to resolve: a
    /// declaration's next token is the name it binds, and `(` is not a name.
    /// Deciding here rather than inside the declaration parser is what keeps
    /// the two forms from sharing a recovery path — a half-parsed `let (a, `
    /// must not fall back to "a variable called `(`".
    pub(crate) fn at_destructuring_binding(&self) -> bool {
        if !matches!(self.peek(), Token::Let) {
            return false;
        }
        if matches!(self.peek_ahead(1), Token::Mut) {
            return matches!(self.peek_ahead(2), Token::LParen);
        }
        matches!(self.peek_ahead(1), Token::LParen)
    }

    /// Parse `let (a, b) = expr;` / `let mut (a, b) = expr;` — one initialiser,
    /// several names.
    ///
    /// The initialiser is mandatory and the type annotations are absent, both
    /// by construction: there is nothing to take apart without a value, and
    /// each name's type is the element's. Saying so here means sema never
    /// receives a destructuring binding it has to reject for missing either.
    ///
    /// One `mut` covers every name: the syntax has no per-name marker, and a
    /// second one would make the tuple a list of declarations rather than one.
    pub(crate) fn parse_destructuring_decl(&mut self) -> Result<DestructureDecl, ParseError> {
        let start = self.current_span();
        self.expect(Token::Let)?;
        let mutability = if self.match_token(&Token::Mut) {
            Mutability::Mutable
        } else {
            Mutability::Immutable
        };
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
            mutability,
            span: start.merge(self.previous_span()),
        })
    }

    /// `mut` is the binding's own marker — `let mut x` is writable, `let x` is
    /// not. A parameter's `mut` is the ownership prefix and is parsed in the
    /// parameter list.
    fn binding_mutability(&mut self) -> Mutability {
        if self.match_token(&Token::Mut) {
            Mutability::Mutable
        } else {
            Mutability::Immutable
        }
    }

    /// Parse a variable declaration, terminating `;` included.
    pub fn parse_variable_decl(&mut self, site: VarDeclSite) -> Result<VariableDecl, ParseError> {
        let decl = self.parse_variable_decl_inner(site)?;
        self.expect_semicolon_recovering();
        Ok(decl)
    }
}
