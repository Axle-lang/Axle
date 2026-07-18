//! Binary and unary operator enums used by `ExpressionKind::Binary`,
//! `ExpressionKind::Unary`, and `ExpressionKind::CompoundAssignment`.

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
    /// `>>>` — logical (zero-fill) right shift. Unlike `>>` (arithmetic,
    /// sign-replicating), the vacated high bits are filled with zero.
    UShiftRight,
    // Range
    Range,
    RangeInclusive,
    // Null coalesce — `a ?? b` returns `a` when non-null, `b` otherwise.
    NullCoalesce,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnaryOp {
    Negate,     // -x
    LogicalNot, // !x
    BitNot,     // ~x
}
