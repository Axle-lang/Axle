use crate::declaration::{Declaration, VariableDecl};
use crate::expression::Expression;
use crate::pattern::ForPattern;
use crate::types::AxleType;
use axle_common::{NodeId, VectorizeHint};
use axle_diagnostics::Span;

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

    /// for index in collection { body }  — iterate over indices
    ForIn {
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

    /// switch (expr) { case X: ... default: ... }
    Switch {
        value: Expression,
        cases: Vec<SwitchCase>,
        default: Option<Block>,
    },

    /// break;
    Break,

    /// continue;
    Continue,

    /// defer statement;
    Defer(Box<Statement>),

    /// unset variable;
    Unset(String),

    /// free(ptr);
    Free(Expression),

    /// throw ExceptionType { fields };
    Throw(Expression),

    /// super(args);
    SuperCall { args: Vec<Expression> },

    /// try { ... } catch (Type name) { ... }
    TryCatch {
        try_block: Block,
        catches: Vec<CatchClause>,
    },

    /// try (resource: Type = init, ...) { body }
    TryResources {
        resources: Vec<ResourceDecl>,
        body: Block,
    },

    /// synchronized (lock) { body } or synchronized { body }
    Synchronized {
        lock: Option<Box<Expression>>,
        body: Block,
    },

    /// A block of statements { ... }
    Block(Box<Block>),

    /// A block of declaration (class, function, etc.)
    Declaration(Declaration),
}

#[derive(Debug, Clone)]
pub struct SwitchCase {
    pub value: Expression,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: crate::pattern::Pattern,
    /// Optional guard expression: `pat if cond => body`. The guard
    /// runs after the pattern matches and before the body; if it
    /// evaluates to `false`, the match continues with the next arm.
    pub guard: Option<Expression>,
    pub body: Expression,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CatchClause {
    /// Type of exception to catch (must be a class extending Exception)
    pub exception_type: AxleType,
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

    #[test]
    fn test_block_creation() {
        let block = Block::empty(Span::new(0, 2));
        assert!(block.statements.is_empty());
    }

    #[test]
    fn test_statement_expression() {
        let expr = Expression::new(
            crate::expression::ExpressionKind::IntLiteral(42),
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
            crate::expression::ExpressionKind::BoolLiteral(true),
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
            crate::expression::ExpressionKind::Identifier("items".to_string()),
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
    fn test_for_in() {
        let iterable = Expression::new(
            crate::expression::ExpressionKind::Identifier("items".to_string()),
            Span::new(12, 17),
            NodeId::new(0),
        );
        let body = Block::empty(Span::new(19, 21));
        let stmt = Statement::new(
            StatementKind::ForIn {
                pattern: ForPattern::Identifier("i".to_string()),
                iterable,
                body,
                vectorize_hint: None,
            },
            Span::new(0, 21),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::ForIn { .. }));
    }

    #[test]
    fn test_for_of_destructure() {
        let iterable = Expression::new(
            crate::expression::ExpressionKind::Identifier("entries".to_string()),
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
    fn test_switch() {
        let value = Expression::new(
            crate::expression::ExpressionKind::Identifier("x".to_string()),
            Span::new(8, 9),
            NodeId::new(0),
        );
        let stmt = Statement::new(
            StatementKind::Switch {
                value,
                cases: vec![],
                default: None,
            },
            Span::new(0, 10),
            NodeId::new(0),
        );
        assert!(matches!(stmt.kind, StatementKind::Switch { .. }));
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
    fn test_free() {
        let expr = Expression::new(
            crate::expression::ExpressionKind::Identifier("ptr".to_string()),
            Span::new(5, 8),
            NodeId::new(0),
        );
        let stmt = Statement::new(StatementKind::Free(expr), Span::new(0, 9), NodeId::new(0));
        assert!(matches!(stmt.kind, StatementKind::Free(_)));
    }

    #[test]
    fn test_return() {
        let expr = Expression::new(
            crate::expression::ExpressionKind::IntLiteral(42),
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
