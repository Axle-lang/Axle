use axle_common::{NodeId, VectorizeHint};
use axle_diagnostics::Span;

use crate::declaration::{Declaration, DestructureDecl, VariableDecl};
use crate::expression::Expression;
use crate::pattern::{ForPattern, Pattern};
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub span: Span,
}

impl Block {
    pub fn new(statements: Vec<Statement>, span: Span) -> Self {
        Self { statements, span }
    }

    pub fn empty(span: Span) -> Self {
        Self {
            statements: vec![],
            span,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Span,
    /// Stable unique identifier assigned by the parser.
    pub id: NodeId,
}

impl Statement {
    pub fn new(kind: StatementKind, span: Span, id: NodeId) -> Self {
        Self { kind, span, id }
    }
}

#[derive(Debug, Clone)]
pub enum StatementKind {
    /// Local variable declaration
    VariableDecl(VariableDecl),

    /// `let (a, b) = expr;` — one initialiser, several names.
    ///
    /// Kept as its own statement rather than lowered by the parser,
    /// because taking a value apart needs to know its shape and the
    /// parser does not: how many elements the initialiser has, and
    /// therefore whether the name list matches it, is something only
    /// sema can answer.
    Destructure(DestructureDecl),

    /// Expression as statement (ex: foo(), x++, spawn foo())
    Expression(Expression),

    /// return expr;
    Return(Option<Expression>),

    /// if (cond) { then } else { else }
    If {
        condition: Expression,
        then_block: Block,
        else_block: Option<Block>,
        else_if: Option<Box<Statement>>,
    },

    /// for (init; cond; update) { body }
    ForLoop {
        init: Option<Box<Statement>>,
        condition: Option<Expression>,
        update: Option<Expression>,
        body: Block,
        /// `@vectorize` / `@vectorize(disable)` decorator — `None`
        /// when the source has no annotation.
        vectorize_hint: Option<VectorizeHint>,
    },

    /// for item of collection { body }  — iterate over values
    ForOf {
        pattern: ForPattern,
        iterable: Expression,
        body: Block,
        vectorize_hint: Option<VectorizeHint>,
    },

    /// while (cond) { body }
    While {
        condition: Expression,
        body: Block,
        vectorize_hint: Option<VectorizeHint>,
    },

    /// do { body } while (cond);
    DoWhile {
        body: Block,
        condition: Expression,
        vectorize_hint: Option<VectorizeHint>,
    },

    /// break;
    Break,

    /// continue;
    Continue,

    /// defer statement;
    Defer(Box<Statement>),

    /// drop value;
    Drop(Expression),

    /// throw ExceptionType { fields };
    Throw(Expression),

    /// super(args);
    SuperCall { args: Vec<Expression> },

    /// try { ... } catch name : Type { ... } finally { ... }
    TryCatch {
        try_block: Block,
        catches: Vec<CatchClause>,
        /// Optional `finally { ... }` block — runs on every exit path
        /// (normal completion, a caught exception, or propagation).
        finally_block: Option<Block>,
    },

    /// try (resource: Type = init, ...) { body } [catch ...] [finally { ... }]
    TryResources {
        resources: Vec<ResourceDecl>,
        body: Block,
        /// `catch` clauses, as on a bare `try` — the resources close before
        /// the first matching one runs.
        catches: Vec<CatchClause>,
        /// Optional `finally { ... }`, which runs after the resources close.
        finally_block: Option<Block>,
    },

    /// synchronized (lock) { body } — the parenthesised lock expression is
    /// required. A block carrying none would fold onto one implicit mutex
    /// shared program-wide, which the language does not offer.
    Synchronized { lock: Box<Expression>, body: Block },

    /// A block of statements { ... }
    Block(Box<Block>),

    /// `unsafe { ... }` — a block whose body is permitted to perform
    /// raw-pointer operations (deref of `ptr<T>`, `i64 ↔ ptr` casts).
    /// Outside such a block sema rejects those operations with E0707.
    /// The marker is preserved here so sema can gate on it; codegen
    /// sees an ordinary block.
    Unsafe(Box<Block>),

    /// A block of declaration (class, function, etc.)
    Declaration(Declaration),
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    /// Optional guard expression: `pat if cond => body`. The guard
    /// runs after the pattern matches and before the body; if it
    /// evaluates to `false`, the match continues with the next arm.
    pub guard: Option<Expression>,
    pub body: Expression,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CatchClause {
    /// Exception types this clause catches. Length 1 for a single
    /// `catch e : T`; length ≥2 for a multi-catch `catch e : X | Y`.
    /// Each must be a class deriving from `Exception`.
    pub exception_types: Vec<AxleType>,
    pub variable_name: String,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ResourceDecl {
    pub name: String,
    pub resource_type: AxleType,
    pub initializer: Expression,
    pub span: Span,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression::ExpressionKind;

    #[test]
    fn test_block_creation() {
        let block = Block::empty(Span::new(0, 2));
        assert!(block.statements.is_empty());
    }

    #[test]
    fn test_statement_expression() {
        let expr = Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        );
        let stmt = Statement::new(
            StatementKind::Expression(expr),
            Span::new(0, 2),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::Expression(_)));
    }

    #[test]
    fn test_statement_break() {
        let stmt = Statement::new(StatementKind::Break, Span::new(0, 5), NodeId::new(0));
        assert!(matches!(stmt.kind, StatementKind::Break));
    }

    #[test]
    fn test_statement_continue() {
        let stmt = Statement::new(StatementKind::Continue, Span::new(0, 8), NodeId::new(0));
        assert!(matches!(stmt.kind, StatementKind::Continue));
    }

    #[test]
    fn test_while_loop() {
        let condition = Expression::new(
            ExpressionKind::BoolLiteral(true),
            Span::new(7, 11),
            NodeId::new(0),
        );
        let body = Block::empty(Span::new(13, 15));
        let stmt = Statement::new(
            StatementKind::While {
                condition,
                body,
                vectorize_hint: None,
            },
            Span::new(0, 15),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::While { .. }));
    }

    #[test]
    fn test_for_of() {
        let iterable = Expression::new(
            ExpressionKind::Identifier("items".to_string()),
            Span::new(13, 18),
            NodeId::new(0),
        );
        let body = Block::empty(Span::new(20, 22));
        let stmt = Statement::new(
            StatementKind::ForOf {
                pattern: ForPattern::Identifier("item".to_string()),
                iterable,
                body,
                vectorize_hint: None,
            },
            Span::new(0, 22),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
    }

    #[test]
    fn test_for_of_destructure() {
        let iterable = Expression::new(
            ExpressionKind::Identifier("entries".to_string()),
            Span::new(20, 27),
            NodeId::new(0),
        );
        let body = Block::empty(Span::new(29, 31));
        let stmt = Statement::new(
            StatementKind::ForOf {
                pattern: ForPattern::Destructure(vec!["key".to_string(), "value".to_string()]),
                iterable,
                body,
                vectorize_hint: None,
            },
            Span::new(0, 31),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::ForOf { .. }));
    }

    #[test]
    fn test_defer() {
        let inner = Statement::new(StatementKind::Break, Span::new(6, 11), NodeId::new(0));
        let stmt = Statement::new(
            StatementKind::Defer(Box::new(inner)),
            Span::new(0, 11),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::Defer(_)));
    }

    #[test]
    fn test_drop() {
        let expr = Expression::new(
            ExpressionKind::Identifier("ptr".to_string()),
            Span::new(5, 8),
            NodeId::new(0),
        );
        let stmt = Statement::new(StatementKind::Drop(expr), Span::new(0, 9), NodeId::new(0));
        assert!(matches!(stmt.kind, StatementKind::Drop(_)));
    }

    #[test]
    fn test_return() {
        let expr = Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(7, 9),
            NodeId::new(0),
        );
        let stmt = Statement::new(
            StatementKind::Return(Some(expr)),
            Span::new(0, 9),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::Return(Some(_))));
    }
}
