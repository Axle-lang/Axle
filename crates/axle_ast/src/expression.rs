use crate::statement::{Block, MatchArm};
use crate::types::AxleType;
use axle_common::{NodeId, Span};

#[derive(Debug, Clone)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub span: Span,
    /// Stable unique identifier assigned by the parser.
    pub id: NodeId,
    /// Type resolved — filled by axle_sema, None before.
    pub resolved_type: Option<AxleType>,
}

impl Expression {
    pub fn new(kind: ExpressionKind, span: Span, id: NodeId) -> Self {
        Self {
            kind,
            span,
            id,
            resolved_type: None,
        }
    }

    pub fn with_type(kind: ExpressionKind, span: Span, ty: AxleType, id: NodeId) -> Self {
        Self {
            kind,
            span,
            id,
            resolved_type: Some(ty),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ExpressionKind {
    // === Literals ===
    IntLiteral(i64),
    FloatLiteral(f64),
    StringLiteral(String),
    CharLiteral(char),
    BoolLiteral(bool),
    NullLiteral,

    /// String interpolation: "Hello ${name}!"
    /// Decomposed into concatenation by parser
    StringInterpolation(Vec<StringPart>),

    // === Identifiers ===
    Identifier(String),

    /// this
    This,

    // === Binary operators ===
    Binary {
        left: Box<Expression>,
        op: BinaryOp,
        right: Box<Expression>,
    },

    // === Unary operators ===
    Unary {
        op: UnaryOp,
        operand: Box<Expression>,
    },

    // === Access ===
    /// expr.field
    FieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// expr?.field (safe navigation)
    SafeFieldAccess {
        object: Box<Expression>,
        field: String,
    },

    /// expr[index]
    IndexAccess {
        object: Box<Expression>,
        index: Box<Expression>,
    },

    /// Namespace::name (scoped path access like Color::Red)
    ScopedPath {
        namespace: Box<Expression>,
        name: String,
    },

    // === Calls ===
    /// func(args)
    FunctionCall {
        callee: Box<Expression>,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// object.method(args)
    MethodCall {
        object: Box<Expression>,
        method: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    // === Allocation ===
    /// malloc<T>(count)
    Malloc {
        target_type: AxleType,
        count: Box<Expression>,
    },

    /// new ClassName(args)
    New {
        class_name: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    // === Ownership & Memory ===
    /// Compiler-inserted: arena-allocated object (replaces New when escape analysis confirms local)
    ArenaAllocate {
        class_name: String,
        args: Vec<Expression>,
        generic_args: Vec<AxleType>,
    },

    /// Compiler-inserted: increment reference count when shared<T> stored in collection
    RefcountIncrement {
        object: Box<Expression>,
    },

    /// Compiler-inserted: decrement reference count when shared<T> removed from collection
    RefcountDecrement {
        object: Box<Expression>,
    },

    // === Concurrency ===
    /// spawn expression
    Spawn(Box<Expression>),

    /// async { block } — creates a Future without explicit function
    /// TODO(axle_parser): not yet parsed — planned for async block support
    AsyncBlock(Block),

    /// { statements... } — block expression (e.g., match arm body, inline block)
    Block(Block),

    // === Struct/class initialization ===
    /// StructName { field1: val1, field2: val2 }
    StructInit {
        name: String,
        fields: Vec<FieldInit>,
    },

    /// [expr1, expr2, ...]
    ArrayInit(Vec<Expression>),

    /// (expr1, expr2) — tuple
    TupleInit(Vec<Expression>),

    // === Pointers ===
    /// &expr (address of)
    AddressOf(Box<Expression>),

    /// *expr (dereference)
    Dereference(Box<Expression>),

    // === Type operations ===
    /// expr as Type
    Cast {
        expr: Box<Expression>,
        target_type: AxleType,
    },

    /// expr is Type
    TypeCheck {
        expr: Box<Expression>,
        check_type: AxleType,
    },

    /// expr !is Type
    /// TODO(axle_parser): not yet parsed — negated type check support planned
    TypeCheckNot {
        expr: Box<Expression>,
        check_type: AxleType,
    },

    // === Ternary ===
    /// cond ? then : else
    Ternary {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
    },

    // === Lambda ===
    /// (params) => expr or (params) => { block }
    /// Optional async keyword: async (params) => expr
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
        is_async: bool,
    },

    // === Assignment ===
    /// variable = expr
    Assignment {
        target: Box<Expression>,
        value: Box<Expression>,
    },

    /// variable += expr (and other compound)
    CompoundAssignment {
        target: Box<Expression>,
        op: BinaryOp,
        value: Box<Expression>,
    },

    // === Post/Pre increment ===
    /// expr++
    PostIncrement(Box<Expression>),
    /// expr--
    PostDecrement(Box<Expression>),
    /// ++expr
    PreIncrement(Box<Expression>),
    /// --expr
    PreDecrement(Box<Expression>),

    // === Future operations ===
    /// future.await() or future.await(timeout: 2000)
    Await {
        future: Box<Expression>,
        timeout: Option<Box<Expression>>,
    },

    // === Match expression ===
    /// match value { arm1, arm2, ... }
    /// In Axle, match is an expression (returns a value) like Rust.
    /// StatementKind::Match exists for parser compatibility but semantically
    /// wraps this ExpressionKind::Match inside StatementKind::Expression.
    Match {
        value: Box<Expression>,
        arms: Vec<MatchArm>,
    },

    /// Parsing error — placeholder
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryOp {
    // Arithmetic
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    // Comparison
    Eq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    // Logical
    And,
    Or,
    // Bitwise
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    // Range
    Range,
    RangeInclusive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnaryOp {
    Negate,     // -x
    LogicalNot, // !x
    BitNot,     // ~x
}

#[derive(Debug, Clone)]
pub struct FieldInit {
    pub name: String,
    pub value: Expression,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StringPart {
    Literal(String),
    Expression(Box<Expression>),
}

#[derive(Debug, Clone)]
pub struct LambdaParam {
    pub name: String,
    pub param_type: Option<AxleType>,
}

#[derive(Debug, Clone)]
pub enum LambdaBody {
    Expression(Box<Expression>),
    Block(Block),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_int_literal() {
        let expr = Expression::new(ExpressionKind::IntLiteral(42), Span::new(0, 2), NodeId::new(0));
        assert!(matches!(expr.kind, ExpressionKind::IntLiteral(42)));
        assert_eq!(expr.resolved_type, None);
    }

    #[test]
    fn test_expression_with_type() {
        let expr = Expression::with_type(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            AxleType::I32,
            NodeId::new(0),
        );
        assert_eq!(expr.resolved_type, Some(AxleType::I32));
    }

    #[test]
    fn test_binary_operation() {
        let left = Expression::new(ExpressionKind::IntLiteral(1), Span::new(0, 1), NodeId::new(0));
        let right = Expression::new(ExpressionKind::IntLiteral(2), Span::new(4, 5), NodeId::new(0));
        let expr = Expression::new(
            ExpressionKind::Binary {
                left: Box::new(left),
                op: BinaryOp::Add,
                right: Box::new(right),
            },
            Span::new(0, 5),
            NodeId::new(0),
        );
        assert!(matches!(
            expr.kind,
            ExpressionKind::Binary {
                op: BinaryOp::Add,
                ..
            }
        ));
    }

    #[test]
    fn test_unary_operation() {
        let operand = Expression::new(ExpressionKind::IntLiteral(5), Span::new(1, 2), NodeId::new(0));
        let expr = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(operand),
            },
            Span::new(0, 2),
            NodeId::new(0),
        );
        assert!(matches!(
            expr.kind,
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                ..
            }
        ));
    }

    #[test]
    fn test_function_call() {
        let callee = Expression::new(
            ExpressionKind::Identifier("foo".to_string()),
            Span::new(0, 3),
            NodeId::new(0),
        );
        let arg = Expression::new(ExpressionKind::IntLiteral(42), Span::new(4, 6), NodeId::new(0));
        let expr = Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(callee),
                args: vec![arg],
                generic_args: vec![],
            },
            Span::new(0, 7),
            NodeId::new(0),
        );
        assert!(matches!(expr.kind, ExpressionKind::FunctionCall { .. }));
    }

    #[test]
    fn test_method_call() {
        let object = Expression::new(
            ExpressionKind::Identifier("obj".to_string()),
            Span::new(0, 3),
            NodeId::new(0),
        );
        let expr = Expression::new(
            ExpressionKind::MethodCall {
                object: Box::new(object),
                method: "foo".to_string(),
                args: vec![],
                generic_args: vec![],
            },
            Span::new(0, 8),
            NodeId::new(0),
        );
        assert!(matches!(expr.kind, ExpressionKind::MethodCall { .. }));
    }

    #[test]
    fn test_field_access() {
        let object = Expression::new(
            ExpressionKind::Identifier("obj".to_string()),
            Span::new(0, 3),
            NodeId::new(0),
        );
        let expr = Expression::new(
            ExpressionKind::FieldAccess {
                object: Box::new(object),
                field: "x".to_string(),
            },
            Span::new(0, 5),
            NodeId::new(0),
        );
        assert!(matches!(expr.kind, ExpressionKind::FieldAccess { .. }));
    }

    #[test]
    fn test_array_init() {
        let elem1 = Expression::new(ExpressionKind::IntLiteral(1), Span::new(1, 2), NodeId::new(0));
        let elem2 = Expression::new(ExpressionKind::IntLiteral(2), Span::new(4, 5), NodeId::new(0));
        let expr = Expression::new(
            ExpressionKind::ArrayInit(vec![elem1, elem2]),
            Span::new(0, 6),
            NodeId::new(0),
        );
        assert!(matches!(expr.kind, ExpressionKind::ArrayInit(_)));
    }

    #[test]
    fn test_ternary() {
        let cond = Expression::new(ExpressionKind::BoolLiteral(true), Span::new(0, 4), NodeId::new(0));
        let then_expr = Expression::new(ExpressionKind::IntLiteral(1), Span::new(7, 8), NodeId::new(0));
        let else_expr = Expression::new(ExpressionKind::IntLiteral(2), Span::new(11, 12), NodeId::new(0));
        let expr = Expression::new(
            ExpressionKind::Ternary {
                condition: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            Span::new(0, 12),
            NodeId::new(0),
        );
        assert!(matches!(expr.kind, ExpressionKind::Ternary { .. }));
    }

    #[test]
    fn test_spawn() {
        let inner = Expression::new(
            ExpressionKind::Identifier("foo".to_string()),
            Span::new(6, 9),
            NodeId::new(0),
        );
        let expr = Expression::new(ExpressionKind::Spawn(Box::new(inner)), Span::new(0, 9), NodeId::new(0));
        assert!(matches!(expr.kind, ExpressionKind::Spawn(_)));
    }
}
