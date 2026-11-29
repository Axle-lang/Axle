//! Leaf-expression helpers: operator precedence, operator spellings, and
//! literal re-quoting.
//!
//! The precedence table mirrors the parser's binding powers so the
//! dispatcher can reconstruct exactly the parentheses the surface grammar
//! needs — parentheses are not stored on the AST, so this table is the
//! correctness anchor for round-tripping.
//!
//! The escaping helpers turn an AST literal (whose payload is already
//! unescaped) back into a source-legal token.

use axle_ast::{BinaryOp, ExpressionKind, UnaryOp};

/// Precedence of an atom or a tightly-binding postfix chain — above every
/// operator, so atoms never take parentheses.
pub(crate) const ATOM_PREC: u8 = 100;

/// Precedence of a prefix operator and of the word-prefixed verbs (`spawn`,
/// `await`, `share`, …): the operand binds tighter than any binary operator.
pub(crate) const PREFIX_PREC: u8 = 27;

/// Precedence of a member access, a call and an index: the postfix chain that
/// binds tighter than any prefix operator.
pub(crate) const MEMBER_PREC: u8 = 29;

/// Precedence of an expression's outermost operator, mirroring the
/// parser's binding powers.
///
/// Exhaustive on purpose: a new [`ExpressionKind`] must declare where it binds,
/// so a form added to the grammar cannot silently read as an atom and lose the
/// parentheses its operand position demands.
pub(crate) fn expr_prec(kind: &ExpressionKind) -> u8 {
    match kind {
        ExpressionKind::Lambda { .. } => 1,
        ExpressionKind::Assignment { .. } | ExpressionKind::CompoundAssignment { .. } => 2,
        ExpressionKind::CatchExpr { .. } => 3,
        ExpressionKind::Ternary { .. } => 4,
        ExpressionKind::Binary { op, .. } => bin_prec(op),
        ExpressionKind::TypeCheck { .. } => 17,
        ExpressionKind::Cast { .. } => 25,
        ExpressionKind::Unary { .. }
        | ExpressionKind::AddressOf(_)
        | ExpressionKind::Dereference(_)
        | ExpressionKind::Share(_)
        | ExpressionKind::Unshare(_)
        | ExpressionKind::Downgrade(_)
        | ExpressionKind::Upgrade(_)
        | ExpressionKind::Copy(_)
        | ExpressionKind::Own(_)
        | ExpressionKind::Mutable(_)
        | ExpressionKind::PreIncrement(_)
        | ExpressionKind::PreDecrement(_)
        | ExpressionKind::Spawn(_)
        | ExpressionKind::Await(_)
        | ExpressionKind::AwaitAll(_) => PREFIX_PREC,
        ExpressionKind::PostIncrement(_) | ExpressionKind::PostDecrement(_) => 28,
        ExpressionKind::FunctionCall { .. }
        | ExpressionKind::MethodCall { .. }
        | ExpressionKind::SafeMethodCall { .. }
        | ExpressionKind::FieldAccess { .. }
        | ExpressionKind::SafeFieldAccess { .. }
        | ExpressionKind::TupleAccess { .. }
        | ExpressionKind::IndexAccess { .. }
        | ExpressionKind::ScopedPath { .. } => MEMBER_PREC,
        ExpressionKind::IntLiteral(_)
        | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::StringLiteral(_)
        | ExpressionKind::CharLiteral(_)
        | ExpressionKind::BoolLiteral(_)
        | ExpressionKind::NullLiteral
        | ExpressionKind::StringInterpolation(_)
        | ExpressionKind::Identifier(_)
        | ExpressionKind::SelfExpr
        | ExpressionKind::PrimitiveType(_)
        | ExpressionKind::NamedArg { .. }
        | ExpressionKind::SizeOf(_)
        | ExpressionKind::OffsetOf { .. }
        | ExpressionKind::NewArray { .. }
        | ExpressionKind::New { .. }
        | ExpressionKind::ArenaAllocate { .. }
        | ExpressionKind::RefcountIncrement { .. }
        | ExpressionKind::RefcountDecrement { .. }
        | ExpressionKind::AsyncBlock(_)
        | ExpressionKind::Block(_)
        | ExpressionKind::StructInit { .. }
        | ExpressionKind::ArrayInit(_)
        | ExpressionKind::Spread(_)
        | ExpressionKind::ArrayRepeat { .. }
        | ExpressionKind::TupleInit(_)
        | ExpressionKind::Match { .. }
        | ExpressionKind::MatchType { .. }
        | ExpressionKind::Error => ATOM_PREC,
    }
}

/// Left binding power of a binary operator.
pub(crate) fn bin_prec(op: &BinaryOp) -> u8 {
    match op {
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

/// Surface symbol for a binary operator.
pub(crate) fn bin_sym(op: &BinaryOp) -> &'static str {
    match op {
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

/// Surface symbol for a unary operator.
pub(crate) fn unary_sym(op: &UnaryOp) -> &'static str {
    match op {
        UnaryOp::Negate => "-",
        UnaryOp::LogicalNot => "!",
        UnaryOp::BitNot => "~",
    }
}

/// Render a float so it always re-parses as a float (a value with no
/// fractional or exponent part gains a `.0`).
pub(crate) fn float_to_text(n: f64) -> String {
    let s = format!("{}", n);
    if s.contains(['.', 'e', 'E']) {
        s
    } else {
        format!("{}.0", s)
    }
}

/// Re-quote a string literal, escaping the characters the lexer would
/// otherwise mis-read.
pub(crate) fn escape_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    out.push_str(&escape_body(s, '"'));
    out.push('"');
    out
}

/// Re-quote a char literal.
pub(crate) fn escape_char(c: char) -> String {
    format!("'{}'", escape_body(&c.to_string(), '\''))
}

/// Escape the body of a string-interpolation literal segment (the same
/// rules as a plain string, kept inside the surrounding quotes).
pub(crate) fn escape_in_interp(s: &str) -> String {
    escape_body(s, '"')
}

/// Escape backslashes, the active `quote`, and the common control
/// characters into source-legal escape sequences.
fn escape_body(s: &str, quote: char) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_float_lit_adds_decimal_for_whole_value() {
        assert_eq!(float_to_text(1.0), "1.0");
        assert_eq!(float_to_text(1.5), "1.5");
    }

    #[test]
    fn test_escape_string_escapes_quote_and_newline() {
        assert_eq!(escape_string("a\"b\nc"), "\"a\\\"b\\nc\"");
    }

    #[test]
    fn test_bin_prec_orders_mul_above_add() {
        assert!(bin_prec(&BinaryOp::Mul) > bin_prec(&BinaryOp::Add));
    }
}
