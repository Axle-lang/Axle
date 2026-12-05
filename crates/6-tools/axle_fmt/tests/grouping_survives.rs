//! Grouping parentheses survive formatting wherever they change the tree.
//!
//! The identity gate erases parentheses, so `(a + b) * c` read back as
//! `a + b * c` is a token-stream match. What stops it is the lowering, and this
//! file is the net under the lowering: every case goes through
//! `format_checked` at several widths (a narrow one forces the operators to
//! wrap), and the formatted text must parse to the same tree as the source
//! once the `parenthesized` marker, spans and node ids are ignored.

use axle_fmt::{format_checked, FmtConfig, FormatBudget, Outcome};

/// Debug fields that name a place or an author's spelling, not the tree.
const NON_STRUCTURAL_FIELDS: [&str; 5] =
    ["span: ", "extent: ", "block: ", "id: ", "parenthesized: "];

/// Widths: one that never wraps, and two that force the operators onto
/// continuation lines.
const WIDTHS: [usize; 3] = [100, 30, 20];

const EXPRESSIONS: [&str; 18] = [
    "(alpha + beta) * gamma",
    "!(alpha && beta)",
    "-(alpha + beta)",
    "(alpha ?? beta) ? gamma : delta",
    "alpha - (beta - gamma)",
    "alpha / (beta * gamma)",
    "(alpha || beta) && gamma",
    "(alpha ? beta : gamma) + delta",
    "(alpha + beta).field",
    "(alpha ?? beta).method(gamma)",
    "-(-alpha)",
    "~(alpha | beta)",
    "(alpha + beta)[gamma]",
    "callee((alpha + beta) * gamma, delta - (alpha - beta))",
    "alpha * (beta + gamma) * delta",
    "(alpha - beta) - gamma",
    "((alpha + beta)) * gamma",
    "!(alpha == beta) && (gamma || delta)",
];

/// The length of the Debug value that starts `text`: up to the first `,` or
/// closing delimiter at depth zero, quoted text skipped.
fn value_length(text: &str) -> usize {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (index, c) in text.char_indices() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                (false, _) => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => match depth {
                0 => return index,
                _ => depth -= 1,
            },
            ',' if depth == 0 => return index,
            _ => {}
        }
    }
    text.len()
}

/// `debug` without every `key` field and its value.
fn without_field(debug: &str, key: &str) -> String {
    let mut out = String::with_capacity(debug.len());
    let mut rest = debug;
    while let Some(at) = rest.find(key) {
        out.push_str(&rest[..at]);
        let value = &rest[at + key.len()..];
        rest = &value[value_length(value)..];
    }
    out.push_str(rest);
    out
}

/// The tree of `source`, as text that ignores grouping, places and ids.
fn tree_of(source: &str) -> String {
    let tokens = axle_lexer::tokenize(source).expect("the source lexes");
    let program = axle_parser::parse(tokens).expect("the source parses");
    NON_STRUCTURAL_FIELDS
        .iter()
        .fold(format!("{program:?}"), |text, key| {
            without_field(&text, key)
        })
}

fn program_returning(expression: &str) -> String {
    format!("fn f(alpha : i32,  beta : i32 ) : i32 {{\n  return   {expression} ;\n}}\n")
}

#[test]
fn test_grouping_parentheses_survive_formatting_at_every_width() {
    for expression in EXPRESSIONS {
        let source = program_returning(expression);
        let expected = tree_of(&source);
        for width in WIDTHS {
            let cfg = FmtConfig {
                max_line_width: width,
                ..Default::default()
            };
            let formatted = match format_checked(&source, &cfg, &FormatBudget::default()) {
                Outcome::Changed(formatted) => formatted.text,
                Outcome::Unchanged => source.clone(),
                Outcome::Refused(refusal) => {
                    panic!("`{expression}` at width {width} was refused: {refusal}")
                }
            };
            assert_eq!(
                tree_of(&formatted),
                expected,
                "`{expression}` at width {width} changed its grouping:\n{formatted}"
            );
        }
    }
}

#[test]
fn test_tree_comparison_tells_a_dropped_grouping_from_a_kept_one() {
    let grouped = tree_of(&program_returning("(alpha + beta) * gamma"));
    let dropped = tree_of(&program_returning("alpha + beta * gamma"));
    let redundant = tree_of(&program_returning("((alpha + beta)) * gamma"));
    assert_ne!(grouped, dropped, "the comparison cannot see precedence");
    assert_eq!(
        grouped, redundant,
        "redundant parentheses are not structure"
    );
}
