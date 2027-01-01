//! A resolved call's arguments as the user wrote them.
//!
//! Sema prepends an instance method's receiver to `HirCallExpr::args` (it
//! mirrors the synthetic `self` at `params[0]`), so `args[i]` is the user's
//! argument `i - 1` for such a call. Hover, signature help and inlay hints
//! all pair an argument with a parameter slot; they ask this module for the
//! slot so none of them re-decides how many leading entries are not the
//! user's.
//!
//! Entry: a resolved call plus the live rope. Exit: a [`UserArgIndex`] that
//! indexes the parameters the signature spells (`self` excluded), counted
//! from argument spans when the cursor is inside one and from the lexer's
//! token stream otherwise, so a comma in a comment, a string or a nested
//! call never advances the slot.

use ropey::Rope;

use axle_diagnostics::SourceId;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr};
use axle_hir::program::HirProgram;

use axle_lexer::{tokenize_recovering, SpannedToken, Token};

/// Position of an argument among the arguments the user wrote — the receiver
/// of a method call is not one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct UserArgIndex {
    pub(crate) slot: usize,
}

impl UserArgIndex {
    /// The slot as the `u32` LSP's `activeParameter` carries, saturating.
    pub(crate) fn as_lsp(self) -> u32 {
        u32::try_from(self.slot).unwrap_or(u32::MAX)
    }

    /// The slot the cursor occupies in `call`'s argument list. `call_end` is
    /// the end of the call expression's span.
    ///
    /// An argument whose span holds the cursor answers directly. Between
    /// arguments (on a comma, in whitespace, past the last one) no span holds
    /// it, so the separators between the list's opening `(` and the cursor
    /// are counted on tokens.
    pub(crate) fn at_cursor(
        rope: &Rope,
        hir: &HirProgram,
        call: &HirCallExpr,
        call_end: u32,
        source: SourceId,
        cursor: u32,
    ) -> Self {
        if let Some(index) = CallArguments::of(call, hir).index_containing(source, cursor) {
            return index;
        }
        let list_start = call.callee_span.end();
        Self {
            slot: separators_before(rope, list_start, call_end.max(cursor), cursor),
        }
    }
}

/// The user-written arguments of one call.
pub(crate) struct CallArguments<'a> {
    user_args: &'a [HirExpr],
}

impl<'a> CallArguments<'a> {
    /// The arguments of `call` with any leading receiver entry dropped.
    pub(crate) fn of(call: &'a HirCallExpr, hir: &HirProgram) -> Self {
        let skipped = receiver_slots(&call.target, hir);
        Self {
            user_args: call.args.get(skipped..).unwrap_or_default(),
        }
    }

    /// The arguments the user wrote, in order.
    pub(crate) fn written(&self) -> &'a [HirExpr] {
        self.user_args
    }

    /// The argument at `index`, `None` past the last one written.
    pub(crate) fn get(&self, index: UserArgIndex) -> Option<&'a HirExpr> {
        self.user_args.get(index.slot)
    }

    /// The argument whose span (in `source`) holds `offset`.
    pub(crate) fn index_containing(&self, source: SourceId, offset: u32) -> Option<UserArgIndex> {
        self.user_args
            .iter()
            .position(|arg| arg.span.contains(source, offset))
            .map(|slot| UserArgIndex { slot })
    }
}

/// How many leading `args` entries the target puts in front of the user's
/// arguments. Exhaustive: a new call shape must say where its receiver is. A static
/// method is reached through its class like any other, and has no receiver.
fn receiver_slots(target: &HirCallTarget, hir: &HirProgram) -> usize {
    match target {
        HirCallTarget::Method { class, method } => {
            let callee = hir.resolve_method(*class, *method);
            match callee.map(|function| function.kind) {
                Some(HirFunctionKind::StaticMethod { .. }) => 0,
                Some(_) | None => 1,
            }
        }
        HirCallTarget::TraitMethod { .. } => 1,
        HirCallTarget::Function(_)
        | HirCallTarget::Constructor(_)
        | HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => 0,
    }
}

/// Top-level commas strictly before `cursor` in the argument list that the
/// first `(` at or after `list_start` opens, reading the rope in
/// `list_start..list_end`.
///
/// Comments are not tokens and strings are single tokens, so neither
/// contributes a separator. Bracket depth is tracked over `()`, `[]` and
/// `{}`; the list's own closer ends the count, since a cursor past it is no
/// longer in the list. A type-argument list (`g<A, B>(x)`) is skipped whole,
/// so its commas separate nothing. `0` when the range is not a valid slice of
/// the rope.
pub(crate) fn separators_before(rope: &Rope, list_start: u32, list_end: u32, cursor: u32) -> usize {
    if list_start >= list_end {
        return 0;
    }
    let Some(slice) = rope.get_byte_slice(list_start as usize..list_end as usize) else {
        return 0;
    };
    let text = slice.to_string();
    let cursor_in_text = cursor.saturating_sub(list_start) as usize;
    let (tokens, _) = tokenize_recovering(&text, SourceId::ANONYMOUS);

    let mut depth = 0usize;
    let mut separators = 0usize;
    let mut index = 0usize;
    while let Some(token) = tokens.get(index) {
        if token.span.start() as usize >= cursor_in_text {
            break;
        }
        if let Some(close) = generic_list_close(&tokens, index) {
            index = close + 1;
            continue;
        }
        index += 1;
        match &token.token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace => match depth {
                // Closes something opened before the list began.
                0 => {}
                // The list's own closer: the cursor is beyond it.
                1 => break,
                _ => depth -= 1,
            },
            Token::Comma if depth == 1 => separators += 1,
            _ => {}
        }
    }
    separators
}

/// The index of the `>` closing the type-argument list that the `<` at
/// `open` starts, `None` when that `<` is not one.
///
/// A `<` is a type-argument opener only when an identifier precedes it, a
/// balanced closer follows with nothing but type-shaped tokens in between, and
/// the closer is followed by what can follow a type: a call, a path, a
/// literal body, an array suffix, or the end of the enclosing argument.
/// A comparison (`a < b`) meets an operator, a literal or the end of the token
/// stream first, and `a < b, c > d` is a pair of comparisons because an
/// operand follows its `>`. Its commas separate type arguments, not call
/// arguments.
///
/// The lexer glues adjacent closers (`>>`, `>>>`), which the list closes as
/// many levels; a glued closer reaching past the list's own depth is a shift.
fn generic_list_close(tokens: &[SpannedToken], open: usize) -> Option<usize> {
    let opens_after_name = open
        .checked_sub(1)
        .and_then(|before| tokens.get(before))
        .is_some_and(|t| matches!(t.token, Token::Identifier(_)));
    let opener = tokens.get(open)?;
    if !opens_after_name || !matches!(opener.token, Token::Less) {
        return None;
    }
    let mut angle_depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match &token.token {
            Token::Less => angle_depth += 1,
            Token::Greater | Token::ShiftRight | Token::UShiftRight => {
                let levels = match token.token {
                    Token::Greater => 1,
                    Token::ShiftRight => 2,
                    _ => 3,
                };
                angle_depth = angle_depth.checked_sub(levels)?;
                if angle_depth == 0 {
                    return follows_type(tokens.get(index + 1)).then_some(index);
                }
            }
            Token::LParen
            | Token::RParen
            | Token::LBrace
            | Token::RBrace
            | Token::Semicolon
            | Token::Assign
            | Token::Plus
            | Token::Minus
            | Token::Slash
            | Token::Percent
            | Token::Pipe
            | Token::Not
            | Token::IntLiteral(_)
            | Token::FloatLiteral(_)
            | Token::StringLiteral(_)
            | Token::CharLiteral(_) => return None,
            _ => {}
        }
    }
    None
}

/// Whether `next` can follow a type-argument list inside a call's arguments.
/// An operand (an identifier, a literal) cannot: `c > d` is a comparison.
fn follows_type(next: Option<&SpannedToken>) -> bool {
    next.is_some_and(|t| {
        matches!(
            t.token,
            Token::LParen
                | Token::RParen
                | Token::Comma
                | Token::ColonColon
                | Token::LBrace
                | Token::LBracket
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Separators before the cursor placed just before the final `|` marker,
    /// counted from the `(` after the callee `f`.
    fn separators_at_marker(source: &str) -> usize {
        let cursor = source
            .find('|')
            .expect("the source carries a cursor marker");
        let text = source.replace('|', "");
        let rope = Rope::from_str(&text);
        let list_start = 1;
        let list_end = u32::try_from(text.len()).expect("a short fixture");
        let cursor = u32::try_from(cursor).expect("a short fixture");
        separators_before(&rope, list_start, list_end, cursor)
    }

    #[test]
    fn test_separators_before_generic_arguments_not_counted() {
        assert_eq!(separators_at_marker("f(g<i32, i64>(x), |y)"), 1);
    }

    #[test]
    fn test_separators_before_nested_generic_arguments_not_counted() {
        assert_eq!(separators_at_marker("f(new Pair<List<i32>, i64>(), |y)"), 1);
    }

    #[test]
    fn test_separators_before_comparison_commas_still_counted() {
        assert_eq!(separators_at_marker("f(a < b, c, |d)"), 2);
    }

    #[test]
    fn test_separators_before_glued_generic_closer_closes_two_levels() {
        assert_eq!(
            separators_at_marker("f(new Map<string, List<i32>>(), |)"),
            1
        );
    }

    #[test]
    fn test_separators_before_comparison_pair_counts_both_commas() {
        assert_eq!(separators_at_marker("f(a < b, c > d, |)"), 2);
    }

    #[test]
    fn test_separators_before_shift_inside_comparison_is_not_a_generic() {
        assert_eq!(separators_at_marker("f(a < b >> c, d, |)"), 2);
    }

    #[test]
    fn test_separators_before_plain_arguments_counted() {
        assert_eq!(separators_at_marker("f(a, b, |c)"), 2);
    }
}
