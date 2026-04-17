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

use crate::error::ParseError;
use axle_ast::{Expression, ExpressionKind, NodeId, Program, Span};
use axle_ast::{SpannedToken, Token};

/// Core parser structure.
pub struct Parser {
    pub(super) tokens: Vec<SpannedToken>,
    pub(super) pos: usize,
    pub(super) errors: Vec<ParseError>,
    pub(super) next_node_id: u32,
}

impl Parser {
    pub fn new(tokens: Vec<SpannedToken>) -> Self {
        Self {
            tokens,
            pos: 0,
            errors: vec![],
            next_node_id: 0,
        }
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
        axle_ast::Statement::new(kind, span, id)
    }

    /// Parse entire program.
    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let start = self.current_span();
        let mut declarations = vec![];

        // Skip any leading doc comments.
        self.skip_doc_comments();

        while !self.is_at_end() {
            // Skip any doc comments before declarations.
            self.skip_doc_comments();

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
        Ok(Program::new(declarations, span))
    }
}
