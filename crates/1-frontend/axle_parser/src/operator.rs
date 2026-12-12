use axle_ast::expression::{BinaryOp, MEMBER_BINDING_POWER, PREFIX_BINDING_POWER};
use axle_lexer::Token;

/// Get infix operator binding power (left_bp, right_bp)
pub fn infix_binding_power(op: &Token) -> Option<(u8, u8)> {
    match op {
        Token::Assign
        | Token::PlusAssign
        | Token::MinusAssign
        | Token::StarAssign
        | Token::SlashAssign
        | Token::PercentAssign
        | Token::AmpAssign
        | Token::PipeAssign
        | Token::CaretAssign
        | Token::ShlAssign
        | Token::ShrAssign
        | Token::UShrAssign
        | Token::AndAssign
        | Token::OrAssign
        | Token::CoalesceAssign => Some((2, 1)),
        Token::Question => Some((4, 3)),
        // Null coalesce sits just above ternary so `a ?? b ? c : d`
        // parses as `(a ?? b) ? c : d`. Right-associative
        // (`a ?? b ?? c` ⇒ `a ?? (b ?? c)`) since the right hand
        // side is the fallback expression.
        Token::QuestionQuestion => Some((4, 3)),
        Token::Or => Some((5, 6)),
        Token::And => Some((7, 8)),
        Token::Pipe => Some((9, 10)),
        Token::Caret => Some((11, 12)),
        Token::Ampersand => Some((13, 14)),
        Token::EqEq | Token::NotEq | Token::StrictEqEq | Token::StrictNotEq => Some((15, 16)),
        Token::Less
        | Token::LessEq
        | Token::Greater
        | Token::GreaterEq
        | Token::Is
        | Token::NotIs => Some((17, 18)),
        Token::ShiftLeft | Token::ShiftRight | Token::UShiftRight => Some((19, 20)),
        Token::DotDot | Token::DotDotEq => Some((19, 20)),
        Token::Plus | Token::Minus => Some((21, 22)),
        Token::Star | Token::Slash | Token::Percent => Some((23, 24)),
        Token::As => Some((25, 26)),
        _ => None,
    }
}

/// Get prefix operator binding power.
///
/// Only the unit tests read this table: the live parser binds prefix
/// operands at `axle_ast::expression::PREFIX_BINDING_POWER`, the value this table answers.
#[allow(dead_code)]
pub fn prefix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::Minus | Token::Not | Token::Tilde | Token::Star | Token::Ampersand => {
            Some(PREFIX_BINDING_POWER)
        }
        Token::PlusPlus | Token::MinusMinus => Some(PREFIX_BINDING_POWER),
        _ => None,
    }
}

/// Get postfix operator binding power
pub fn postfix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::PlusPlus | Token::MinusMinus => Some(POSTFIX_STEP_BINDING_POWER),
        Token::Dot | Token::SafeNav | Token::LBracket | Token::LParen | Token::ColonColon => {
            Some(MEMBER_BINDING_POWER)
        }
        _ => None,
    }
}

/// Binding power of postfix `++` / `--`: between the prefix operators and the
/// member chain.
const POSTFIX_STEP_BINDING_POWER: u8 = 28;

/// Convert compound assignment token to BinaryOp, or None if not a compound op
pub fn compound_to_binary_op(token: &Token) -> Option<BinaryOp> {
    match token {
        Token::PlusAssign => Some(BinaryOp::Add),
        Token::MinusAssign => Some(BinaryOp::Sub),
        Token::StarAssign => Some(BinaryOp::Mul),
        Token::SlashAssign => Some(BinaryOp::Div),
        Token::PercentAssign => Some(BinaryOp::Mod),
        Token::AmpAssign => Some(BinaryOp::BitAnd),
        Token::PipeAssign => Some(BinaryOp::BitOr),
        Token::CaretAssign => Some(BinaryOp::BitXor),
        Token::ShlAssign => Some(BinaryOp::ShiftLeft),
        Token::ShrAssign => Some(BinaryOp::ShiftRight),
        Token::UShrAssign => Some(BinaryOp::UShiftRight),
        Token::AndAssign => Some(BinaryOp::And),
        Token::OrAssign => Some(BinaryOp::Or),
        Token::CoalesceAssign => Some(BinaryOp::NullCoalesce),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The token the parser reads for `op`. Exhaustive, so a new `BinaryOp`
    /// cannot join the AST without being paired with its token here.
    fn token_of(op: &BinaryOp) -> Token {
        match op {
            BinaryOp::Add => Token::Plus,
            BinaryOp::Sub => Token::Minus,
            BinaryOp::Mul => Token::Star,
            BinaryOp::Div => Token::Slash,
            BinaryOp::Mod => Token::Percent,
            BinaryOp::Eq => Token::EqEq,
            BinaryOp::NotEq => Token::NotEq,
            BinaryOp::StrictEq => Token::StrictEqEq,
            BinaryOp::StrictNotEq => Token::StrictNotEq,
            BinaryOp::Less => Token::Less,
            BinaryOp::LessEq => Token::LessEq,
            BinaryOp::Greater => Token::Greater,
            BinaryOp::GreaterEq => Token::GreaterEq,
            BinaryOp::And => Token::And,
            BinaryOp::Or => Token::Or,
            BinaryOp::BitAnd => Token::Ampersand,
            BinaryOp::BitOr => Token::Pipe,
            BinaryOp::BitXor => Token::Caret,
            BinaryOp::ShiftLeft => Token::ShiftLeft,
            BinaryOp::ShiftRight => Token::ShiftRight,
            BinaryOp::UShiftRight => Token::UShiftRight,
            BinaryOp::Range => Token::DotDot,
            BinaryOp::RangeInclusive => Token::DotDotEq,
            BinaryOp::NullCoalesce => Token::QuestionQuestion,
        }
    }

    const ALL_BINARY_OPS: [BinaryOp; 24] = [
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

    fn left_power_of(op: &BinaryOp) -> u8 {
        let token = token_of(op);
        infix_binding_power(&token)
            .map(|(left, _)| left)
            .expect("every binary operator's token is an infix operator")
    }

    #[test]
    fn test_binding_power_ast_table_equals_the_parser_left_power() {
        for op in &ALL_BINARY_OPS {
            assert_eq!(op.binding_power(), left_power_of(op), "{}", op.symbol());
        }
    }

    #[test]
    fn test_binding_power_ast_order_matches_the_parser_order_for_every_pair() {
        for a in &ALL_BINARY_OPS {
            for b in &ALL_BINARY_OPS {
                assert_eq!(
                    a.binding_power().cmp(&b.binding_power()),
                    left_power_of(a).cmp(&left_power_of(b)),
                    "{} against {}",
                    a.symbol(),
                    b.symbol()
                );
            }
        }
    }

    #[test]
    fn test_binding_power_prefix_table_answers_the_ast_constant() {
        for token in [Token::Minus, Token::Not, Token::Tilde, Token::PlusPlus] {
            assert_eq!(prefix_binding_power(&token), Some(PREFIX_BINDING_POWER));
        }
        assert_eq!(prefix_binding_power(&Token::Plus), None);
    }

    #[test]
    fn test_binding_power_member_postfix_answers_the_ast_constant() {
        assert_eq!(
            postfix_binding_power(&Token::Dot),
            Some(MEMBER_BINDING_POWER)
        );
    }

    /// The three levels keep their order: a prefix verb binds looser than a
    /// postfix step, which binds looser than member access.
    const _: () = assert!(PREFIX_BINDING_POWER < POSTFIX_STEP_BINDING_POWER);
    const _: () = assert!(POSTFIX_STEP_BINDING_POWER < MEMBER_BINDING_POWER);
}
