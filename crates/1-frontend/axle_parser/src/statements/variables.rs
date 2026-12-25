//! Variable declaration parsing — one binding form, one constant form.
//!
//! A binding is `let name [: type] [= value]` or `var name [: type] [= value]`:
//! a `let` is never reassigned, a `var` may be. A file-scope constant is
//! `const name [: type] = value`. Both are parsed here because they share a
//! shape; the site decides which one a declaration may be, and each is refused at the other's site by
//! name rather than left to read as an expression — `x : i32 = 0;` and
//! `Tile t = …;` both parse as *something*, and the diagnostic would then
//! point at the wrong thing.

use axle_common::edit_distance;

use axle_ast::declaration::{DestructureBinding, DestructureDecl, Mutability, VariableDecl};

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages::{
    self, ERR_DECLARATION_NEEDS_KEYWORD, ERR_LET_MUT_IS_VAR, HINT_LET_MUT_IS_VAR,
};
use crate::parser::Parser;

/// The words that begin a statement and are followed by a name: what a misspelt
/// first word is compared with.
const STATEMENT_KEYWORDS: [&str; 10] = [
    "return", "throw", "await", "spawn", "drop", "defer", "let", "var", "const", "match",
];

/// Which declaration site a variable declaration is being parsed at.
///
/// The two differ in which keywords they accept, not in what they build: a
/// binding is `let` or `var`, and a file-scope item additionally takes `const`.
/// That extra spelling is the one a constant is written with — at file scope a
/// `let` and a `const` are the same immutable global, neither carrying runtime
/// storage — and it is refused inside a body, where `const` would read as a
/// promise the language does not keep by that word.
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
            VarDeclSite::FileScope if self.match_token(&Token::Const) => Mutability::Immutable,
            VarDeclSite::Binding | VarDeclSite::FileScope => self.binding_keyword()?,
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

    /// `true` when the cursor is on `let (` or `var (` — a destructuring
    /// binding rather than a single name. `let mut (` answers `true` too, so
    /// the refusal of `let mut` is the one the author reads.
    ///
    /// Three tokens of lookahead settle it with no ambiguity to resolve: a
    /// declaration's next token is the name it binds, and `(` is not a name.
    /// Deciding here rather than inside the declaration parser is what keeps
    /// the two forms from sharing a recovery path — a half-parsed `let (a, `
    /// must not fall back to "a variable called `(`".
    pub(crate) fn at_destructuring_binding(&self) -> bool {
        match (self.peek(), self.peek_ahead(1)) {
            (Token::Let | Token::Var, Token::LParen) => true,
            (Token::Let, Token::Mut) => matches!(self.peek_ahead(2), Token::LParen),
            _ => false,
        }
    }

    /// Parse `let (a, b) = expr;` / `var (a, b) = expr;` — one initialiser,
    /// several names.
    ///
    /// The initialiser is mandatory and the type annotations are absent, both
    /// by construction: there is nothing to take apart without a value, and
    /// each name's type is the element's. Saying so here means sema never
    /// receives a destructuring binding it has to reject for missing either.
    ///
    /// One keyword covers every name: the syntax has no per-name marker, and a
    /// second one would make the tuple a list of declarations rather than one.
    pub(crate) fn parse_destructuring_decl(&mut self) -> Result<DestructureDecl, ParseError> {
        let start = self.current_span();
        let mutability = self.binding_keyword()?;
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

    /// The binding keyword: `let` for a name never reassigned, `var` for one
    /// that may be.
    ///
    /// `mut` is not a binding marker: it says a callee writes through a
    /// parameter, and nothing else. `let mut` is refused by name and pointed
    /// at `var`.
    fn binding_keyword(&mut self) -> Result<Mutability, ParseError> {
        match self.peek() {
            Token::Var => {
                self.advance();
                Ok(Mutability::Mutable)
            }
            Token::Let if matches!(self.peek_ahead(1), Token::Mut) => {
                self.advance();
                Err(self.error_hint(ERR_LET_MUT_IS_VAR, HINT_LET_MUT_IS_VAR))
            }
            Token::Let => {
                self.advance();
                Ok(Mutability::Immutable)
            }
            _ => Err(self.declaration_without_keyword()),
        }
    }

    /// The refusal of `word name …`: a misspelt keyword when `word` is close to
    /// one, and otherwise a declaration that lacks its `let`.
    fn declaration_without_keyword(&self) -> ParseError {
        if let Token::Identifier(word) = self.peek() {
            if let Some(keyword) = edit_distance::closest(&word, STATEMENT_KEYWORDS) {
                return self.error_hint(
                    &messages::misspelled_keyword(&word),
                    &messages::hint_misspelled_keyword(keyword),
                );
            }
        }
        let name = match self.peek_ahead(1) {
            Token::Identifier(name) => name,
            _ => "name".to_string(),
        };
        self.error_hint(
            ERR_DECLARATION_NEEDS_KEYWORD,
            &messages::hint_declaration_needs_keyword(&name),
        )
    }

    /// Parse a variable declaration, terminating `;` included.
    pub fn parse_variable_decl(&mut self, site: VarDeclSite) -> Result<VariableDecl, ParseError> {
        let decl = self.parse_variable_decl_inner(site)?;
        self.expect_semicolon_recovering();
        Ok(decl)
    }
}
