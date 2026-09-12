//! Core parser infrastructure.
//!
//! This module provides the `Parser` struct which maintains parsing
//! state (position, tokens, errors) and the top-level `parse_program`
//! driver. Token-level navigation lives in [`cursor`]; error
//! accumulation and speculative backtracking live in [`recovery`].
//!
//! Public entry points are exposed here. Sub-modules extend `Parser`
//! with their own `impl` blocks.
//!
//! - **Navigation**: `peek`, `advance`, `check`, `match_token`,
//!   `expect` — defined in [`cursor`].
//! - **Parsing entry points**: `parse_program`, `parse_declaration`,
//!   `parse_statement`, `parse_expression`, `parse_type` — defined
//!   here or in thematic sibling modules.
//! - **Recovery**: `error`, `error_hint`, `add_error`, `synchronize`,
//!   `with_speculation` — defined in [`recovery`].

mod cursor;
mod recovery;

#[cfg(test)]
mod tests;

use axle_ast::{Expression, ExpressionKind, NodeId, Program, Span, Statement};
use axle_common::limits;

use axle_lexer::{SpannedToken, Token};

use crate::error::ParseError;
use crate::messages;

/// Core parser structure.
pub struct Parser {
    pub(super) tokens: Vec<SpannedToken>,
    pub(super) pos: usize,
    pub(super) errors: Vec<ParseError>,
    pub(super) next_node_id: u32,
    /// Undo log for the in-place token splits `expect_generic_close` performs
    /// (`>>` → `>`, `>=` → `=`, …). Each entry records `(index, original token)`
    /// so [`with_speculation`](Self::with_speculation) can restore a rewritten
    /// slot when a turbofish speculation rolls back — otherwise a failed
    /// speculation permanently corrupts the stream and a valid `a >> b` /
    /// `a >= b` re-parses as the wrong tree (a silent misparse).
    pub(super) token_splits: Vec<(usize, Token)>,
    /// Current recursive-descent nesting depth (expressions + types), bounded by
    /// [`axle_common::limits::MAX_PARSE_DEPTH`] via [`with_depth`](Self::with_depth)
    /// so pathological input returns a `ParseError` instead of overflowing the
    /// OS stack (a DoS on the `axle build` / LSP public entry).
    pub(super) depth: usize,
    /// Whether a `{` at the cursor opens a **block** rather than a struct
    /// literal — true only in a head position, where a construct's body
    /// follows its expression with nothing between them (`if x { }`,
    /// `while x { }`, `match x { }`, `for a of xs { }`).
    ///
    /// This is the whole answer to `Name {`. The alternative is to look at
    /// what is *inside* the braces, and every such rule has to guess: a
    /// literal written entirely in shorthand carries no colon, an empty one
    /// carries nothing at all, and `Opts { }` is then indistinguishable from
    /// `if flag { }` by content alone. Position is not a guess — the parser
    /// knows which construct it is reading.
    ///
    /// Cleared by [`parse_expression`](Self::parse_expression), which every
    /// bracketed context goes through, so `if f(P { a: 1 }) { }` reads the
    /// literal it contains while the head itself stays restricted.
    pub(super) brace_opens_block: bool,
}

impl Parser {
    pub fn new(tokens: Vec<SpannedToken>) -> Self {
        Self {
            tokens,
            pos: 0,
            errors: vec![],
            next_node_id: 0,
            token_splits: vec![],
            depth: 0,
            brace_opens_block: false,
        }
    }

    /// Run `f` on a parser opened over a fragment of this one's input — the
    /// `${…}` hole of a string interpolation — sharing the node-id counter
    /// with it.
    ///
    /// Ids are unique within one parsed program by construction: one minter,
    /// a fresh number each time. A sub-parser left with a counter of its own
    /// starts again at zero and hands out ids this parser has already given
    /// away, so two unrelated nodes answer to the same one and whatever keys
    /// on it reads the wrong node.
    pub(crate) fn with_sub_parser<T>(
        &mut self,
        tokens: Vec<SpannedToken>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let mut sub = Self::new(tokens);
        sub.next_node_id = self.next_node_id;
        let out = f(&mut sub);
        self.next_node_id = sub.next_node_id;
        out
    }

    /// Run `f` one recursion level deeper, returning a `ParseError` instead of
    /// recursing past [`axle_common::limits::MAX_PARSE_DEPTH`]. Wraps the two
    /// unbounded recursion entries (`parse_expression_bp`, `parse_type`); the
    /// depth is always decremented, including on the error path.
    pub(super) fn with_depth<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        self.depth += 1;
        if self.depth > limits::MAX_PARSE_DEPTH {
            self.depth -= 1;
            return Err(ParseError::new(
                messages::PARSE_NESTING_TOO_DEEP,
                self.current_span(),
            ));
        }
        let result = f(self);
        self.depth -= 1;
        result
    }

    /// Generate next NodeId.
    pub fn next_id(&mut self) -> NodeId {
        let id = NodeId::new(self.next_node_id);
        self.next_node_id += 1;
        id
    }

    /// Create expression helper — assigns a fresh NodeId.
    pub(crate) fn make_expr(&mut self, kind: ExpressionKind, span: Span) -> Expression {
        let id = self.next_id();
        Expression::new(kind, span, id)
    }

    /// Create statement helper — assigns a fresh NodeId.
    pub(crate) fn make_stmt(
        &mut self,
        kind: axle_ast::StatementKind,
        span: Span,
    ) -> axle_ast::Statement {
        let id = self.next_id();
        Statement::new(kind, span, id)
    }

    /// Parse entire program.
    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let start = self.current_span();
        let mut declarations = vec![];

        // Skip any leading doc comments.
        self.skip_doc_comments();

        // Libraries named by an `extern "<abi>" from "<lib>" { … }` block.
        // The block is the one declaration form that yields *many*, so it is
        // recognised here rather than inside `parse_declaration`, whose
        // contract is one declaration per call.
        let mut link_libs: Vec<String> = Vec::new();

        while !self.is_at_end() {
            // Skip any doc comments before declarations.
            self.skip_doc_comments();

            if self.at_extern_block() {
                match self.parse_extern_block() {
                    Ok((decls, lib)) => {
                        declarations.extend(decls);
                        if !link_libs.contains(&lib) {
                            link_libs.push(lib);
                        }
                    }
                    Err(e) => {
                        self.add_error(e);
                        self.synchronize();
                        self.skip_doc_comments();
                    }
                }
                continue;
            }

            match self.parse_declaration() {
                Ok(decl) => declarations.push(decl),
                Err(e) => {
                    self.add_error(e);
                    self.synchronize();
                    // Skip any doc comments after error recovery.
                    self.skip_doc_comments();
                }
            }
        }

        let span = start.merge(self.previous_span());
        Ok(Program::with_link_libs(declarations, span, link_libs))
    }
}
