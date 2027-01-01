//! The operators of the description's expressions: what a node computes lane by
//! lane, and what a lane the scalar loop would skip may cost.
//!
//! Entry: none; plain data the caller names its operations with. Exit: the
//! questions the checks ask of an operator (shift, bitwise, whether it may
//! trap) answered by the operator itself, so no check reads a spelling.

/// A unary lane-wise operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    /// Arithmetic negation.
    Negate,
    /// Bitwise complement.
    Complement,
}

/// A binary lane-wise operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    Div,
    /// `%`: the sign of the result follows the dividend, as the scalar one does.
    Rem,
    /// `&`.
    And,
    /// `|`.
    Or,
    /// `^`.
    Xor,
    /// `<<`: the right operand is the count, the same for every lane.
    ShiftLeft,
    /// `>>`: arithmetic on a signed lane, logical on an unsigned one.
    ShiftRight,
    /// `>>>`: logical on every lane.
    ShiftRightLogical,
}

impl BinaryOp {
    /// `true` for the operators that treat a lane as bits and have no float form.
    pub fn is_bitwise(self) -> bool {
        match self {
            BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Xor
            | BinaryOp::ShiftLeft
            | BinaryOp::ShiftRight
            | BinaryOp::ShiftRightLogical => true,
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => false,
        }
    }

    /// `true` for the operators whose right operand counts bits.
    pub fn is_shift(self) -> bool {
        matches!(
            self,
            BinaryOp::ShiftLeft | BinaryOp::ShiftRight | BinaryOp::ShiftRightLogical
        )
    }
}

/// How two masks join, lane by lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskOp {
    /// The lanes where both masks hold.
    And,
    /// The lanes where either mask holds.
    Or,
}

/// A lane-wise comparison, producing a mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
}

/// Whether evaluating an operation for a lane the scalar loop would not reach
/// could trap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrapRisk {
    /// Total on every operand.
    Cannot,
    /// Traps on some operand (an integer division by anything but a safe literal).
    May,
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_BINARY: [BinaryOp; 11] = [
        BinaryOp::Add,
        BinaryOp::Sub,
        BinaryOp::Mul,
        BinaryOp::Div,
        BinaryOp::Rem,
        BinaryOp::And,
        BinaryOp::Or,
        BinaryOp::Xor,
        BinaryOp::ShiftLeft,
        BinaryOp::ShiftRight,
        BinaryOp::ShiftRightLogical,
    ];

    #[test]
    fn test_binary_op_bitwise_holds_for_the_bit_operators_and_the_shifts_only() {
        let bitwise: Vec<BinaryOp> = EVERY_BINARY
            .into_iter()
            .filter(|op| op.is_bitwise())
            .collect();
        assert_eq!(
            bitwise,
            [
                BinaryOp::And,
                BinaryOp::Or,
                BinaryOp::Xor,
                BinaryOp::ShiftLeft,
                BinaryOp::ShiftRight,
                BinaryOp::ShiftRightLogical,
            ]
        );
    }

    #[test]
    fn test_binary_op_shift_is_the_three_shifts_and_no_bit_operator() {
        let shifts: Vec<BinaryOp> = EVERY_BINARY
            .into_iter()
            .filter(|op| op.is_shift())
            .collect();
        assert_eq!(
            shifts,
            [
                BinaryOp::ShiftLeft,
                BinaryOp::ShiftRight,
                BinaryOp::ShiftRightLogical,
            ]
        );
        assert!(!BinaryOp::Xor.is_shift());
        assert!(!BinaryOp::And.is_shift());
    }

    #[test]
    fn test_binary_op_a_shift_is_bitwise_but_an_arithmetic_op_is_neither() {
        for op in [BinaryOp::Add, BinaryOp::Div, BinaryOp::Rem] {
            assert!(!op.is_bitwise() && !op.is_shift(), "{op:?}");
        }
        assert!(BinaryOp::ShiftRight.is_bitwise() && BinaryOp::ShiftRight.is_shift());
    }
}
