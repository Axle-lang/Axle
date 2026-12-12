//! Operator → surface-spelling tables for the HIR pretty-printer.
//! One exhaustive match per operator family, so a new op variant
//! breaks this module until its spelling is decided.

use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, LogicOp};

pub(super) fn arith_op_str(op: ArithOp) -> &'static str {
    match op {
        ArithOp::Add => "+",
        ArithOp::Sub => "-",
        ArithOp::Mul => "*",
        ArithOp::Div => "/",
        ArithOp::Mod => "%",
    }
}

pub(super) fn cmp_op_str(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "==",
        CmpOp::NotEq => "!=",
        CmpOp::Less => "<",
        CmpOp::LessEq => "<=",
        CmpOp::Greater => ">",
        CmpOp::GreaterEq => ">=",
    }
}

pub(super) fn logic_op_str(op: LogicOp) -> &'static str {
    match op {
        LogicOp::And => "&&",
        LogicOp::Or => "||",
    }
}

pub(super) fn bit_op_str(op: BitOp) -> &'static str {
    match op {
        BitOp::And => "&",
        BitOp::Or => "|",
        BitOp::Xor => "^",
        BitOp::Shl => "<<",
        BitOp::Shr => ">>",
        BitOp::Ushr => ">>>",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_arith_op_str_all_variants() {
        assert_eq!(arith_op_str(ArithOp::Add), "+");
        assert_eq!(arith_op_str(ArithOp::Sub), "-");
        assert_eq!(arith_op_str(ArithOp::Mul), "*");
        assert_eq!(arith_op_str(ArithOp::Div), "/");
        assert_eq!(arith_op_str(ArithOp::Mod), "%");
    }

    #[test]
    fn test_cmp_op_str_all_variants() {
        assert_eq!(cmp_op_str(CmpOp::Eq), "==");
        assert_eq!(cmp_op_str(CmpOp::NotEq), "!=");
        assert_eq!(cmp_op_str(CmpOp::Less), "<");
        assert_eq!(cmp_op_str(CmpOp::LessEq), "<=");
        assert_eq!(cmp_op_str(CmpOp::Greater), ">");
        assert_eq!(cmp_op_str(CmpOp::GreaterEq), ">=");
    }

    #[test]
    fn test_logic_op_str_all_variants() {
        assert_eq!(logic_op_str(LogicOp::And), "&&");
        assert_eq!(logic_op_str(LogicOp::Or), "||");
    }

    #[test]
    fn test_bit_op_str_all_variants() {
        assert_eq!(bit_op_str(BitOp::And), "&");
        assert_eq!(bit_op_str(BitOp::Or), "|");
        assert_eq!(bit_op_str(BitOp::Xor), "^");
        assert_eq!(bit_op_str(BitOp::Shl), "<<");
        assert_eq!(bit_op_str(BitOp::Shr), ">>");
        assert_eq!(bit_op_str(BitOp::Ushr), ">>>");
    }
}
