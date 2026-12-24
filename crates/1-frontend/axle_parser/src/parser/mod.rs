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
//!   `with_speculation` and its [`Speculation`] verdict — defined in
//!   [`recovery`].

mod cursor;
mod recovery;
mod skip;

pub(crate) use recovery::Speculation;

#[cfg(test)]
mod nesting_tests;
#[cfg(test)]
mod tests;

use axle_common::limits;

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::program::Program;
use axle_ast::statement::Statement;
use axle_ast::{NodeId, Span};

use axle_lexer::{SpannedToken, Token};

use crate::declarations::TopLevelItem;
use crate::error::ParseError;
use crate::messages;

/// Which budget a nested construct is charged to.
///
/// The two kinds are separate because they bound different things. Expressions
/// and types recurse into each other *inside* the parser (a lambda body, a generic
/// argument, a parenthesised operand), so their budget is about the parser's own
/// stack. Statements nest in the tree without the parser re-entering an expression
/// entry, and what their budget protects is every later reader of that tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Nesting {
    /// Expressions and types: they share one budget because they reach each other.
    Expression,
    /// Statements: a block inside a block, an `else if` ladder, a `defer` chain.
    Statement,
}

impl Nesting {
    /// The deepest this kind may nest.
    fn limit(self) -> usize {
        match self {
            Self::Expression => limits::MAX_PARSE_DEPTH,
            Self::Statement => limits::MAX_STATEMENT_DEPTH,
        }
    }

    /// The refusal owed once [`Self::limit`] is passed, spanning the construct that
    /// would have been one level too deep. It names the way out, which makes it a
    /// signposted error: a speculative parse reports it instead of retrying another
    /// reading of the same text, and the block that catches it discards the whole
    /// statement.
    fn refusal(self, span: Span) -> ParseError {
        let (message, hint) = match self {
            Self::Expression => (
                messages::PARSE_NESTING_TOO_DEEP,
                messages::HINT_NESTING_TOO_DEEP,
            ),
            Self::Statement => (
                messages::PARSE_STATEMENT_NESTING_TOO_DEEP,
                messages::HINT_STATEMENT_NESTING_TOO_DEEP,
            ),
        };
        ParseError::with_hint(message, span, hint).discarding_statement()
    }
}

/// The current depth in each [`Nesting`] budget.
#[derive(Debug, Default)]
pub(super) struct NestingDepths {
    expression: usize,
    statement: usize,
}

impl NestingDepths {
    fn of(&mut self, kind: Nesting) -> &mut usize {
        match kind {
            Nesting::Expression => &mut self.expression,
            Nesting::Statement => &mut self.statement,
        }
    }
}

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
    /// How deep the parser currently sits in each kind of nest, bounded through
    /// [`with_depth`](Self::with_depth) so pathological input returns a
    /// `ParseError` instead of overflowing the OS stack (a DoS on the `axle build`
    /// / LSP public entry).
    pub(super) nesting: NestingDepths,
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
            nesting: NestingDepths::default(),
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

    /// Run `f` one level deeper in the `kind` budget, returning a `ParseError`
    /// instead of nesting past [`Nesting::limit`]. The recursion entries wrap
    /// themselves in it (`parse_expression_bp`, `parse_type` and the pattern
    /// parser for [`Nesting::Expression`], `parse_statement` and an `else if` for
    /// [`Nesting::Statement`]); the depth is always decremented, including on the
    /// error path.
    pub(super) fn with_depth<T>(
        &mut self,
        kind: Nesting,
        f: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        let depth = self.nesting.of(kind);
        *depth += 1;
        if *depth > kind.limit() {
            *depth -= 1;
            return Err(kind.refusal(self.current_span()));
        }
        let result = f(self);
        *self.nesting.of(kind) -= 1;
        result
    }

    /// Count one more link of the chain a loop is folding into the tree, refusing
    /// the one that passes [`limits::MAX_EXPRESSION_CHAIN`].
    ///
    /// A chain (`a + b + c`, `a.b().c`, `i32[][]`) is built iteratively, so
    /// [`with_depth`](Self::with_depth) never sees it, yet each link is one more
    /// level for every reader of the tree. `links` is the loop's own tally.
    pub(super) fn count_chain_link(&self, links: &mut usize) -> Result<(), ParseError> {
        *links += 1;
        if *links > limits::MAX_EXPRESSION_CHAIN {
            return Err(ParseError::with_hint(
                messages::PARSE_CHAIN_TOO_LONG,
                self.current_span(),
                messages::HINT_CHAIN_TOO_LONG,
            )
            .discarding_statement());
        }
        Ok(())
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
        kind: axle_ast::statement::StatementKind,
        span: Span,
    ) -> axle_ast::statement::Statement {
        let id = self.next_id();
        Statement::new(kind, span, id)
    }

    /// Parse entire program.
    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let start = self.current_span();
        let mut declarations = vec![];
        let mut empty_extern_blocks = vec![];

        // Skip any leading doc comments.
        self.skip_doc_comments();

        while !self.is_at_end() {
            // Skip any doc comments before declarations.
            self.skip_doc_comments();

            match self.parse_top_level_item() {
                Ok(TopLevelItem::Declarations(mut items)) => declarations.append(&mut items),
                Ok(TopLevelItem::EmptyExternBlock(block)) => empty_extern_blocks.push(block),
                Err(e) => {
                    let resync = e.resynchronises();
                    self.add_error(e);
                    if resync {
                        self.synchronize();
                    }
                    // Skip any doc comments after error recovery.
                    self.skip_doc_comments();
                }
            }
        }

        // Nothing consumed (an empty file): there is no previous token to extend to.
        let span = match self.pos {
            0 => start,
            _ => start.merge(self.previous_span()),
        };
        Ok(Program::new(declarations, span).with_empty_extern_blocks(empty_extern_blocks))
    }
}
