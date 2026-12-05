//! The identity gate: formatted text must be the program it came from.
//!
//! A formatter that renames an identifier, drops a `pub`, swaps an operator or
//! loses a comment still produces text that parses, and a parse-back cannot
//! tell. This gate lexes both texts and compares what formatting may not
//! change: the token stream and the comment texts.
//!
//! What formatting legitimately rewrites is erased first: grouping
//! parentheses, commas and semicolons (added, dropped and normalised by the
//! layout), the `!is` spelling (printed as a negated check), whitespace inside
//! a `${…}` hole, and the order of the top-level `use` declarations of a
//! contiguous run when the config sorts them. Everything else — identifiers,
//! keywords, operators, literal values (the text of a string outside its
//! holes), the comment texts and their order, the position of every statement
//! outside a `use` run — must match exactly. Two punctuation facts are kept
//! because they change the program: the parenthesis of a call (one that
//! follows an identifier) and the comma of a one-element tuple.
//!
//! Entry: the source and the formatted text. Exit: `Ok` or the first
//! [`IdentityDrift`] — a source that does not lex is one
//! ([`IdentityDrift::SourceDoesNotLex`]), never a pass. Not covered, because the stream carries no tree: a
//! changed grouping that adds or removes only parentheses (`(a + b) * c` read
//! as `a + b * c`), the position of a semicolon, an argument moving between
//! commas, and the parentheses of a call that does not follow an identifier
//! (`f<T>(x)`, `g(a)(b)`). The precedence tests pin the first; the
//! fixed-point check catches an unstable one.

use std::fmt::{self, Display, Formatter};
use std::mem;

use axle_lexer::Token;

use crate::config::{FmtConfig, UseSort};

/// What differs between a source and its formatted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityDrift {
    /// The source does not lex, so there is no program to compare against.
    SourceDoesNotLex,
    /// The formatted text does not lex.
    OutputDoesNotLex,
    /// The token streams differ at `index` (counted after erasing what
    /// formatting may rewrite).
    Tokens {
        /// Position of the first difference.
        index: usize,
        /// The token in the source, or `None` past its end.
        before: Option<String>,
        /// The token in the formatted text, or `None` past its end.
        after: Option<String>,
    },
    /// A `!` or `!is` was gained or lost.
    Negations {
        /// How many the source holds.
        before: usize,
        /// How many the formatted text holds.
        after: usize,
    },
    /// The comments differ in count, text or order.
    Comments {
        /// How many comments the source holds.
        before: usize,
        /// How many the formatted text holds.
        after: usize,
    },
}

impl Display for IdentityDrift {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            IdentityDrift::SourceDoesNotLex => {
                write!(f, "the source does not lex, so nothing can be compared")
            }
            IdentityDrift::OutputDoesNotLex => write!(f, "the formatted text does not lex"),
            IdentityDrift::Tokens {
                index,
                before,
                after,
            } => write!(
                f,
                "token {index} changed from {} to {}",
                before.as_deref().unwrap_or("<end>"),
                after.as_deref().unwrap_or("<end>")
            ),
            IdentityDrift::Negations { before, after } => {
                write!(f, "negations changed from {before} to {after}")
            }
            IdentityDrift::Comments { before, after } => {
                write!(f, "comments changed ({before} before, {after} after)")
            }
        }
    }
}

/// Stream entry for the `(` of a call: the parentheses that separate `f(a)`
/// from `f` followed by a grouped `a`.
const CALL_PAREN_KEY: &str = "CallParen";
/// Stream entry for the comma that makes `(a,)` a one-element tuple.
const TUPLE_COMMA_KEY: &str = "TupleComma";
/// Joins the tokens of one `use` declaration into a single sortable entry.
const USE_TOKEN_JOIN: &str = "\u{1f}";

/// Words the lexer reads as identifiers but the language uses as prefix
/// operators (`share x`, `copy x`, `await all xs`): the layout prints their
/// operand without the grouping parentheses an author may have written, so a
/// `(` after one is a grouping, not a call.
const PREFIX_WORDS: [&str; 6] = ["share", "unshare", "downgrade", "upgrade", "copy", "all"];

fn is_prefix_word(name: &str) -> bool {
    PREFIX_WORDS.contains(&name)
}

/// What an open delimiter has seen, to decide on its closing parenthesis
/// whether its comma was the one that makes a tuple.
enum Delimiter {
    /// `(`: whether it can open a tuple (it does not follow a callee, a
    /// generic's closing `>` included), and how it has been used.
    Paren {
        tuple_capable: bool,
        commas: usize,
        last_was_comma: bool,
    },
    /// `[` or `{`: their commas are never a tuple's.
    Other,
}

/// Accumulates the token stream, grouping the top-level `use` declarations
/// that the sorter may permute.
struct StreamBuilder {
    sort_uses: bool,
    stream: Vec<String>,
    unit: Vec<String>,
    unit_is_use: bool,
    use_run: Vec<String>,
}

impl StreamBuilder {
    fn push(&mut self, key: String) {
        self.unit.push(key);
    }

    /// Close the top-level declaration being read. Only a contiguous run of
    /// `use` declarations is order-free (as whole declarations); everything
    /// else keeps its position.
    fn end_unit(&mut self) {
        if self.unit.is_empty() {
            return;
        }
        let unit = mem::take(&mut self.unit);
        let is_use = mem::take(&mut self.unit_is_use);
        match is_use && self.sort_uses {
            true => self.use_run.push(unit.join(USE_TOKEN_JOIN)),
            false => {
                self.flush_use_run();
                self.stream.extend(unit);
            }
        }
    }

    fn flush_use_run(&mut self) {
        let mut run = mem::take(&mut self.use_run);
        run.sort();
        self.stream.extend(run);
    }

    fn finish(mut self) -> Vec<String> {
        self.end_unit();
        self.flush_use_run();
        self.stream
    }
}

/// The parts of a text formatting must preserve.
struct Fingerprint {
    stream: Vec<String>,
    negations: usize,
    comments: Vec<String>,
}

impl Fingerprint {
    fn of(source: &str, sort_uses: bool) -> Option<Fingerprint> {
        let lexed = axle_lexer::tokenize_with_trivia(source).ok()?;
        let mut builder = StreamBuilder {
            sort_uses,
            stream: Vec::with_capacity(lexed.tokens.len()),
            unit: Vec::new(),
            unit_is_use: false,
            use_run: Vec::new(),
        };
        let mut negations = 0usize;
        let mut brace_depth = 0usize;
        let mut open: Vec<Delimiter> = Vec::new();
        let mut after_identifier = false;
        let mut after_generic_close = false;
        for spanned in &lexed.tokens {
            let token = &spanned.token;
            match token {
                Token::Eof | Token::DocComment(_) => continue,
                Token::LParen => {
                    open.push(Delimiter::Paren {
                        tuple_capable: !(after_identifier || after_generic_close),
                        commas: 0,
                        last_was_comma: false,
                    });
                    if after_identifier {
                        builder.push(CALL_PAREN_KEY.to_string());
                    }
                }
                Token::RParen => {
                    // A comma that is a paren group's only one and its last
                    // token is a tuple's; a call or parameter list may add or
                    // drop that comma when it wraps.
                    if let Some(Delimiter::Paren {
                        tuple_capable: true,
                        commas: 1,
                        last_was_comma: true,
                    }) = open.pop()
                    {
                        builder.push(TUPLE_COMMA_KEY.to_string());
                    }
                }
                Token::LBracket => {
                    open.push(Delimiter::Other);
                    builder.push(format!("{token:?}"));
                }
                Token::LBrace => {
                    open.push(Delimiter::Other);
                    brace_depth += 1;
                    builder.push(format!("{token:?}"));
                }
                Token::RBracket => {
                    open.pop();
                    builder.push(format!("{token:?}"));
                }
                Token::RBrace => {
                    open.pop();
                    brace_depth = brace_depth.saturating_sub(1);
                    builder.push(format!("{token:?}"));
                    if brace_depth == 0 && !builder.unit_is_use {
                        builder.end_unit();
                    }
                }
                Token::Comma => {
                    if let Some(Delimiter::Paren {
                        commas,
                        last_was_comma,
                        ..
                    }) = open.last_mut()
                    {
                        *commas += 1;
                        *last_was_comma = true;
                    }
                }
                Token::Semicolon => {
                    if brace_depth == 0 {
                        builder.end_unit();
                    }
                }
                Token::Not => negations += 1,
                Token::NotIs => {
                    negations += 1;
                    builder.push(format!("{:?}", Token::Is));
                }
                Token::StringLiteral(value) => builder.push(string_key(value)),
                Token::Use => {
                    if brace_depth == 0 {
                        builder.unit_is_use = true;
                    }
                    builder.push(format!("{token:?}"));
                }
                other => builder.push(format!("{other:?}")),
            }
            if !matches!(token, Token::Comma) {
                if let Some(Delimiter::Paren { last_was_comma, .. }) = open.last_mut() {
                    *last_was_comma = false;
                }
            }
            after_identifier = matches!(token, Token::Identifier(name) if !is_prefix_word(name));
            after_generic_close = matches!(token, Token::Greater | Token::ShiftRight);
        }
        let stream = builder.finish();
        let comments = lexed
            .comments
            .iter()
            .map(|c| {
                let raw = source
                    .get(c.span.start() as usize..c.span.end() as usize)
                    .unwrap_or("");
                raw.lines().map(str::trim).collect::<Vec<_>>().join("\n")
            })
            .collect();
        Some(Fingerprint {
            stream,
            negations,
            comments,
        })
    }
}

/// A string literal's comparison key: the text outside `${…}` holes is
/// compared exactly, the text inside is compared without whitespace,
/// parentheses and commas, because a hole's expression is reformatted like
/// any other.
fn string_key(value: &str) -> String {
    let mut key = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut hole_depth = 0usize;
    while let Some(c) = chars.next() {
        match (hole_depth, c) {
            (0, '$') if chars.peek() == Some(&'{') => {
                chars.next();
                key.push_str("${");
                hole_depth = 1;
            }
            (0, _) => key.push(c),
            (_, '{') => {
                hole_depth += 1;
                key.push(c);
            }
            (_, '}') => {
                hole_depth = hole_depth.saturating_sub(1);
                key.push(c);
            }
            (_, _) if c.is_whitespace() || matches!(c, '(' | ')' | ',') => {}
            (_, _) => key.push(c),
        }
    }
    format!("StringLiteral({key:?})")
}

/// Check that `after` is `before` reformatted under `cfg`. A `before` that
/// does not lex is refused ([`IdentityDrift::SourceDoesNotLex`]): an identity
/// that cannot be read is not an identity that holds.
#[must_use = "a dropped verdict lets drift through"]
pub fn verify_identity(before: &str, after: &str, cfg: &FmtConfig) -> Result<(), IdentityDrift> {
    // The sort permutes whole top-level `use` declarations; the comments of a
    // run it orders are none (a commented run is left alone), so comments are
    // always compared in order.
    let sort_uses = cfg.use_sort == UseSort::Layers;
    let Some(old) = Fingerprint::of(before, sort_uses) else {
        return Err(IdentityDrift::SourceDoesNotLex);
    };
    let Some(new) = Fingerprint::of(after, sort_uses) else {
        return Err(IdentityDrift::OutputDoesNotLex);
    };

    if old.stream != new.stream {
        let index = old
            .stream
            .iter()
            .zip(&new.stream)
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| old.stream.len().min(new.stream.len()));
        return Err(IdentityDrift::Tokens {
            index,
            before: old.stream.get(index).cloned(),
            after: new.stream.get(index).cloned(),
        });
    }
    if old.negations != new.negations {
        return Err(IdentityDrift::Negations {
            before: old.negations,
            after: new.negations,
        });
    }
    match old.comments == new.comments {
        true => Ok(()),
        false => Err(IdentityDrift::Comments {
            before: old.comments.len(),
            after: new.comments.len(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(before: &str, after: &str) -> Result<(), IdentityDrift> {
        verify_identity(before, after, &FmtConfig::default())
    }

    #[test]
    fn test_identity_accepts_whitespace_parens_and_commas() {
        assert!(check(
            "fn f(a : i32,b : i32) : i32 { return (a+b); }",
            "fn f(a : i32, b : i32) : i32 {\n    return a + b;\n}\n"
        )
        .is_ok());
    }

    #[test]
    fn test_identity_refuses_a_renamed_identifier() {
        let err = check("fn f() : i32 { return a; }", "fn f() : i32 { return b; }")
            .expect_err("a renamed identifier is drift");
        assert!(matches!(err, IdentityDrift::Tokens { .. }));
    }

    #[test]
    fn test_identity_refuses_a_swapped_operator() {
        assert!(check(
            "fn f() : i32 { return a + b; }",
            "fn f() : i32 { return a - b; }"
        )
        .is_err());
    }

    #[test]
    fn test_identity_refuses_a_dropped_negation() {
        let err = check(
            "fn f() : bool { return !a; }",
            "fn f() : bool { return a; }",
        )
        .expect_err("a dropped `!` is drift");
        assert_eq!(
            err,
            IdentityDrift::Negations {
                before: 1,
                after: 0
            }
        );
    }

    #[test]
    fn test_identity_accepts_not_is_spelled_as_a_negated_check() {
        assert!(check(
            "fn f() : bool { return x !is T; }",
            "fn f() : bool { return !(x is T); }"
        )
        .is_ok());
    }

    #[test]
    fn test_identity_refuses_a_lost_comment() {
        let err = check("// keep\nfn f() {}\n", "fn f() {}\n").expect_err("lost comment");
        assert_eq!(
            err,
            IdentityDrift::Comments {
                before: 1,
                after: 0
            }
        );
    }

    #[test]
    fn test_identity_refuses_swapped_comments_without_a_use_sort() {
        assert!(check("// a\n// b\nfn f() {}\n", "// b\n// a\nfn f() {}\n").is_err());
    }

    #[test]
    fn test_identity_allows_use_reordering_only_when_sorting() {
        let before = "use b::X;\nuse a::Y;\n";
        let after = "use a::Y;\nuse b::X;\n";
        assert!(check(before, after).is_ok());
        let unsorted = FmtConfig {
            use_sort: UseSort::None,
            ..Default::default()
        };
        assert!(verify_identity(before, after, &unsorted).is_err());
    }

    #[test]
    fn test_identity_refuses_output_that_does_not_lex() {
        assert_eq!(
            check("fn f() {}", "fn f() { \u{1} }"),
            Err(IdentityDrift::OutputDoesNotLex)
        );
    }

    #[test]
    fn test_identity_refuses_a_source_that_does_not_lex() {
        assert_eq!(
            check("fn f() { \u{1} }", "fn f() {}"),
            Err(IdentityDrift::SourceDoesNotLex)
        );
    }

    #[test]
    fn test_identity_ignores_whitespace_inside_an_interpolation_hole() {
        assert!(check("var s = `a${x+1}b`;", "var s = `a${x + 1}b`;").is_ok());
    }

    #[test]
    fn test_identity_refuses_whitespace_lost_outside_an_interpolation_hole() {
        assert!(check("var s = \"x y ${n}\";", "var s = \"xy ${n}\";").is_err());
        assert!(check("var s = \"x y ${n}\";", "var s = \"x y ${ n }\";").is_ok());
    }

    #[test]
    fn test_identity_refuses_reordered_statements_in_a_file_with_a_use() {
        let before = "use a::B;\nfn f() : void { let a = 1; let b = 2; }\n";
        let after = "use a::B;\nfn f() : void { let b = 2; let a = 1; }\n";
        assert!(check(before, after).is_err());
    }

    #[test]
    fn test_identity_refuses_a_use_moved_across_another_declaration() {
        let before = "use a::B;\nfn f() : void { }\nuse c::D;\n";
        let after = "use a::B;\nuse c::D;\nfn f() : void { }\n";
        assert!(check(before, after).is_err());
    }

    #[test]
    fn test_identity_refuses_a_dropped_one_element_tuple_comma() {
        assert!(check("let t = (1,);", "let t = (1);").is_err());
        assert!(check("let t = (1,);", "let t = (1,);").is_ok());
        assert!(check("let t = (1, 2);", "let t = (1, 2,);").is_ok());
    }

    #[test]
    fn test_identity_refuses_dropped_call_parentheses() {
        assert!(check("let t = f(x);", "let t = f x;").is_err());
        assert!(check("let t = f(x,);", "let t = f(x);").is_ok());
    }
}
