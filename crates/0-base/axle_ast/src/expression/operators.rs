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
    /// `===` — reference identity (see `cmp::identity`).
    StrictEq,
    /// `!==` — the negation of `===`.
    StrictNotEq,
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

impl BinaryOp {
    /// Is this operator's result the type of its operands?
    ///
    /// The arithmetic and bitwise families are; a comparison, a logical
    /// operator and a range are not. The distinction is what lets a declared
    /// slot type reach the literals under an operator (`let a : i8 = 1 + 1`):
    /// where the answer is `false` the slot's type describes the result and
    /// says nothing about what is below it.
    ///
    /// Enumerated with no `_`, so a new operator is classified here rather
    /// than defaulting into either family.
    pub fn keeps_operand_type(&self) -> bool {
        match self {
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Mod
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::ShiftLeft
            | BinaryOp::ShiftRight
            | BinaryOp::UShiftRight => true,
            BinaryOp::Eq
            | BinaryOp::NotEq
            | BinaryOp::StrictEq
            | BinaryOp::StrictNotEq
            | BinaryOp::Less
            | BinaryOp::LessEq
            | BinaryOp::Greater
            | BinaryOp::GreaterEq
            | BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Range
            | BinaryOp::RangeInclusive
            | BinaryOp::NullCoalesce => false,
        }
    }

    /// The operator as it is written in source, for a diagnostic that names it.
    pub fn symbol(&self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            BinaryOp::Eq => "==",
            BinaryOp::NotEq => "!=",
            BinaryOp::StrictEq => "===",
            BinaryOp::StrictNotEq => "!==",
            BinaryOp::Less => "<",
            BinaryOp::LessEq => "<=",
            BinaryOp::Greater => ">",
            BinaryOp::GreaterEq => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::ShiftLeft => "<<",
            BinaryOp::ShiftRight => ">>",
            BinaryOp::UShiftRight => ">>>",
            BinaryOp::Range => "..",
            BinaryOp::RangeInclusive => "..=",
            BinaryOp::NullCoalesce => "??",
        }
    }

    /// Is this operator a shift? A shift's right operand is a **count**, not a
    /// value joined with the left one, which is why it takes neither the
    /// promotion nor the slot's type.
    pub fn is_shift(&self) -> bool {
        matches!(
            self,
            BinaryOp::ShiftLeft | BinaryOp::ShiftRight | BinaryOp::UShiftRight
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnaryOp {
    Negate,     // -x
    LogicalNot, // !x
    BitNot,     // ~x
}
