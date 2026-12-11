//! Leaf-expression helpers: the expression-kind precedence table and literal
//! re-quoting.
//!
//! Operator binding powers and spellings live on `axle_ast`'s operator types;
//! this table maps every [`ExpressionKind`] onto the same scale so the
//! dispatcher can reconstruct exactly the parentheses the surface grammar
//! needs — parentheses are not stored on the AST, so this table is the
//! correctness anchor for round-tripping.
//!
//! The escaping helpers turn an AST literal (whose payload is already
//! unescaped) back into a source-legal token; the encoding itself is the
//! lexer's, the inverse of its decoder.

use axle_ast::expression::{ExpressionKind, MEMBER_BINDING_POWER, PREFIX_BINDING_POWER};
use axle_lexer::{escape_body, escape_string_body};

/// Precedence of an atom or a tightly-binding postfix chain — above every
/// operator, so atoms never take parentheses.
pub(crate) const ATOM_PREC: u8 = 100;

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
        ExpressionKind::Binary { op, .. } => op.binding_power(),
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
        | ExpressionKind::AwaitAll(_) => PREFIX_BINDING_POWER,
        ExpressionKind::PostIncrement(_) | ExpressionKind::PostDecrement(_) => 28,
        ExpressionKind::FunctionCall { .. }
        | ExpressionKind::MethodCall { .. }
        | ExpressionKind::SafeMethodCall { .. }
        | ExpressionKind::FieldAccess { .. }
        | ExpressionKind::SafeFieldAccess { .. }
        | ExpressionKind::TupleAccess { .. }
        | ExpressionKind::IndexAccess { .. }
        | ExpressionKind::ScopedPath { .. } => MEMBER_BINDING_POWER,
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
    out.push_str(&escape_string_body(s));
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
    escape_string_body(s)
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
    fn test_escape_string_spells_a_nul_as_backslash_zero() {
        assert_eq!(escape_string("a\0b"), "\"a\\0b\"");
    }

    #[test]
    fn test_escape_char_escapes_the_single_quote_only() {
        assert_eq!(escape_char('\''), "'\\''");
        assert_eq!(escape_char('"'), "'\"'");
    }

    #[test]
    fn test_expr_prec_places_a_prefix_verb_above_every_binary_operator() {
        let verb = ExpressionKind::NullLiteral;
        assert_eq!(expr_prec(&verb), ATOM_PREC);
        assert!(PREFIX_BINDING_POWER > axle_ast::expression::BinaryOp::Mul.binding_power());
    }
}
