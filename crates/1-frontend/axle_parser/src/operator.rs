use axle_ast::BinaryOp;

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
        Token::EqEq | Token::NotEq | Token::StrictEqEq => Some((15, 16)),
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
/// Retained for the precedence table used by the unit tests; the
/// live parser dispatches prefix operators through
/// [`Parser::parse_prefix_expression`] rather than consulting this
/// table directly. Keeping it gives future Pratt-style experiments
/// a single source of truth.
#[allow(dead_code)]
pub fn prefix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::Minus | Token::Not | Token::Tilde | Token::Star | Token::Ampersand => Some(27),
        Token::PlusPlus | Token::MinusMinus => Some(27),
        _ => None,
    }
}

/// Get postfix operator binding power
pub fn postfix_binding_power(op: &Token) -> Option<u8> {
    match op {
        Token::PlusPlus | Token::MinusMinus => Some(28),
        Token::Dot | Token::SafeNav | Token::LBracket | Token::LParen | Token::ColonColon => {
            Some(29)
        }
        _ => None,
    }
}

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
