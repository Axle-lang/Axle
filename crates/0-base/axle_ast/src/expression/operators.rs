//! Binary and unary operator enums used by `ExpressionKind::Binary`,
//! `ExpressionKind::Unary`, and `ExpressionKind::CompoundAssignment`.
//!
//! Also the operator tables a printer reads: each operator's source spelling and
//! its left binding power. The parser keeps a token-keyed twin of the binding
//! powers (`infix_binding_power` in `axle_parser`'s `operator.rs`); this crate
//! cannot reach it, so agreement between the two is held by a test on the
//! parser side.

/// Binding power of a prefix operator and of the word-prefixed verbs (`spawn`,
/// `await`, `share`, …): the operand binds tighter than any binary operator.
pub const PREFIX_BINDING_POWER: u8 = 27;

/// Binding power of a member access, a call and an index: the postfix chain that
/// binds tighter than any prefix operator.
pub const MEMBER_BINDING_POWER: u8 = 29;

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

    /// Left binding power: how tightly the operator holds its left operand.
    /// A printer parenthesises an operand whose own power is lower than the
    /// slot it sits in, which reconstructs the parentheses the AST drops.
    ///
    /// Range operators share the shift level, as the parser does.
    pub fn binding_power(&self) -> u8 {
        match self {
            BinaryOp::NullCoalesce => 4,
            BinaryOp::Or => 5,
            BinaryOp::And => 7,
            BinaryOp::BitOr => 9,
            BinaryOp::BitXor => 11,
            BinaryOp::BitAnd => 13,
            BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::StrictEq | BinaryOp::StrictNotEq => 15,
            BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => 17,
            BinaryOp::ShiftLeft | BinaryOp::ShiftRight | BinaryOp::UShiftRight => 19,
            BinaryOp::Range | BinaryOp::RangeInclusive => 19,
            BinaryOp::Add | BinaryOp::Sub => 21,
            BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => 23,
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

impl UnaryOp {
    /// The operator as it is written in source.
    pub fn symbol(&self) -> &'static str {
        match self {
            UnaryOp::Negate => "-",
            UnaryOp::LogicalNot => "!",
            UnaryOp::BitNot => "~",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unary_symbol_spells_each_operator() {
        assert_eq!(UnaryOp::Negate.symbol(), "-");
        assert_eq!(UnaryOp::LogicalNot.symbol(), "!");
        assert_eq!(UnaryOp::BitNot.symbol(), "~");
    }

    #[test]
    fn test_binding_power_orders_the_arithmetic_ladder() {
        assert!(BinaryOp::Mul.binding_power() > BinaryOp::Add.binding_power());
        assert!(BinaryOp::Add.binding_power() > BinaryOp::ShiftLeft.binding_power());
        assert!(BinaryOp::ShiftLeft.binding_power() > BinaryOp::Less.binding_power());
        assert!(BinaryOp::Less.binding_power() > BinaryOp::Eq.binding_power());
        assert!(BinaryOp::And.binding_power() > BinaryOp::Or.binding_power());
        assert!(BinaryOp::Or.binding_power() > BinaryOp::NullCoalesce.binding_power());
    }

    #[test]
    fn test_binding_power_keeps_every_infix_below_the_prefix_and_member_levels() {
        let all = [
            BinaryOp::Add,
            BinaryOp::Sub,
            BinaryOp::Mul,
            BinaryOp::Div,
            BinaryOp::Mod,
            BinaryOp::Eq,
            BinaryOp::NotEq,
            BinaryOp::StrictEq,
            BinaryOp::StrictNotEq,
            BinaryOp::Less,
            BinaryOp::LessEq,
            BinaryOp::Greater,
            BinaryOp::GreaterEq,
            BinaryOp::And,
            BinaryOp::Or,
            BinaryOp::BitAnd,
            BinaryOp::BitOr,
            BinaryOp::BitXor,
            BinaryOp::ShiftLeft,
            BinaryOp::ShiftRight,
            BinaryOp::UShiftRight,
            BinaryOp::Range,
            BinaryOp::RangeInclusive,
            BinaryOp::NullCoalesce,
        ];
        for op in &all {
            assert!(op.binding_power() < PREFIX_BINDING_POWER, "{}", op.symbol());
        }
    }

    /// A prefix verb binds looser than member access: `-a.b` is `-(a.b)`.
    const _: () = assert!(PREFIX_BINDING_POWER < MEMBER_BINDING_POWER);

    #[test]
    fn test_binding_power_matches_the_formatter_table() {
        assert_eq!(BinaryOp::Add.binding_power(), 21);
        assert_eq!(BinaryOp::Range.binding_power(), 19);
        assert_eq!(BinaryOp::NullCoalesce.binding_power(), 4);
    }
}
