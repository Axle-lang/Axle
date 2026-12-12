//! The bounds on how deep the parser lets a tree grow.
//!
//! Every reader of the tree — sema's lowering, the formatter, the language
//! server — recurses once per level of it, and the parser is the only place that
//! can refuse a tree before they meet it. Three shapes deepen it: expressions and
//! types nesting inside each other, statements nesting inside statements, and a
//! chain a loop folds one link at a time. A guard for one family says nothing
//! about the others, so each family has its own test, and each asserts the same
//! three things:
//!
//! - the construct just inside the bound parses, with no error;
//! - one past the bound earns **one** error — not a cascade, not a panic — that
//!   names the way out;
//! - the statements after the refused construct are still read.

use axle_ast::declaration::DeclarationKind;
use axle_ast::program::Program;
use axle_ast::statement::StatementKind;
use axle_common::limits::{MAX_EXPRESSION_CHAIN, MAX_PARSE_DEPTH, MAX_STATEMENT_DEPTH};
use axle_lexer::tokenize;

use crate::error::ParseError;

/// Far past every bound: where a missing guard overflows the stack.
const RUNAWAY: usize = 5000;

fn parse(source: &str) -> (Program, Vec<ParseError>) {
    let tokens = tokenize(source).expect("the source lexes");
    crate::parse_recovering(tokens)
}

fn body(statements: &str) -> String {
    format!("fn main() : i32 {{ {statements} return 7; }}")
}

fn clean(source: &str) {
    let errors = parse(source).1;
    assert!(errors.is_empty(), "inside the bound: {errors:#?}");
}

/// The one error `source` earns, which must carry a way out.
fn refusal(source: &str) -> ParseError {
    let mut errors = parse(source).1;
    assert_eq!(
        errors.len(),
        1,
        "one refusal must earn one error: {errors:#?}"
    );
    let error = errors.remove(0);
    assert!(
        error.is_signposted(),
        "a refusal names the way out: {error:#?}"
    );
    error
}

/// Whether `main`'s body still ends in its `return`, which proves the statements
/// after a refused construct were read and the refused one was dropped whole.
fn main_still_returns(source: &str) -> bool {
    let program = parse(source).0;
    program
        .declarations
        .iter()
        .find_map(|d| match &d.kind {
            DeclarationKind::Function(f) if f.name == "main" => Some(f),
            _ => None,
        })
        .and_then(|f| f.body.statements.last())
        .is_some_and(|s| matches!(s.kind, StatementKind::Return(Some(_))))
}

/// Both sides of one bound, for a family whose source is `build(n)`.
fn bounded(limit: usize, build: impl Fn(usize) -> String, phrase: &str) {
    clean(&build(limit));
    let over = build(limit + 1);
    let error = refusal(&over);
    assert!(
        error.message.contains(phrase),
        "the refusal says what it refused: {error:#?}"
    );
    assert!(
        main_still_returns(&over),
        "the statement after the refusal is still read"
    );
    // Far past the bound it is the same single refusal, and the process lives.
    refusal(&build(RUNAWAY));
}

// ── Statements ───────────────────────────────────────────────────────────────

/// The innermost statement of a nest of `levels` constructs sits one level
/// deeper than the last of them, so a nest of `MAX_STATEMENT_DEPTH - 1` is the
/// deepest the bound admits.
const DEEPEST_NEST: usize = MAX_STATEMENT_DEPTH - 1;

fn nest(open: &str, close: &str, levels: usize) -> String {
    body(&format!(
        "{}let x : i32 = 1;{}",
        open.repeat(levels),
        close.repeat(levels)
    ))
}

#[test]
fn test_statement_nesting_blocks_are_bounded() {
    bounded(
        DEEPEST_NEST,
        |n| nest("{ ", " }", n),
        "statements are nested too deeply",
    );
}

#[test]
fn test_statement_nesting_ifs_are_bounded() {
    bounded(
        DEEPEST_NEST,
        |n| nest("if (true) { ", " }", n),
        "statements are nested too deeply",
    );
}

#[test]
fn test_statement_nesting_loops_are_bounded() {
    bounded(
        DEEPEST_NEST,
        |n| nest("while (true) { ", " }", n),
        "statements are nested too deeply",
    );
    bounded(
        DEEPEST_NEST,
        |n| nest("for (i of 0..3) { ", " }", n),
        "statements are nested too deeply",
    );
}

#[test]
fn test_statement_nesting_unsafe_and_try_and_synchronized_are_bounded() {
    bounded(
        DEEPEST_NEST,
        |n| nest("unsafe { ", " }", n),
        "statements are nested too deeply",
    );
    bounded(
        DEEPEST_NEST,
        |n| nest("try { ", " } catch e : Exception { }", n),
        "statements are nested too deeply",
    );
    bounded(
        DEEPEST_NEST,
        |n| nest("synchronized (a) { ", " }", n),
        "statements are nested too deeply",
    );
}

#[test]
fn test_statement_nesting_match_arms_are_bounded() {
    bounded(
        DEEPEST_NEST,
        |n| nest("match 1 { _ => { ", " } }", n),
        "statements are nested too deeply",
    );
}

#[test]
fn test_statement_nesting_a_defer_chain_is_bounded() {
    bounded(
        DEEPEST_NEST,
        |n| body(&format!("{}println(\"x\");", "defer ".repeat(n))),
        "statements are nested too deeply",
    );
}

/// Every `else if` is one more level of the tree, and the loop that reads it
/// re-enters `parse_if` without passing through `parse_statement`.
#[test]
fn test_statement_nesting_an_else_if_ladder_is_bounded() {
    let ladder = |links: usize| {
        body(&format!(
            "if (false) {{ }} {}",
            "else if (false) { } ".repeat(links)
        ))
    };
    bounded(DEEPEST_NEST, ladder, "statements are nested too deeply");
}

/// A refusal consumes the construct it refused, up to its last part: the `else`
/// of the refused `if` must not be left to be read as a statement of its own.
/// The `if` here is the first statement past the bound, so it is refused whole.
#[test]
fn test_statement_nesting_a_refused_if_takes_its_else_with_it() {
    let source = body(&format!(
        "{}if (true) {{ let a : i32 = 1; }} else {{ let b : i32 = 2; }}{}",
        "{ ".repeat(MAX_STATEMENT_DEPTH),
        " }".repeat(MAX_STATEMENT_DEPTH)
    ));
    refusal(&source);
    assert!(main_still_returns(&source));
}

/// The depth is how deep, not how many: a thousand statements in a row, each of
/// them a block, never accumulate.
#[test]
fn test_statement_nesting_siblings_do_not_accumulate() {
    clean(&body(&"{ let x : i32 = 1; } ".repeat(1000)));
    clean(&body(&"if (true) { } ".repeat(1000)));
}

// ── Expressions and types ────────────────────────────────────────────────────

fn wrapped(open: &str, inner: &str, close: &str, levels: usize) -> String {
    format!("{}{}{}", open.repeat(levels), inner, close.repeat(levels))
}

#[test]
fn test_expression_nesting_parentheses_are_bounded() {
    let source = |n| body(&format!("let x = {};", wrapped("(", "1", ")", n)));
    refusal(&source(RUNAWAY));
    assert!(main_still_returns(&source(RUNAWAY)));
    clean(&source(MAX_PARSE_DEPTH / 2));
}

#[test]
fn test_expression_nesting_generic_arguments_are_bounded_without_a_cascade() {
    let source = |n| body(&format!("let x : {} = 0;", wrapped("Box<", "i32", ">", n)));
    let error = refusal(&source(RUNAWAY));
    assert!(error.message.contains("nesting is too deep"), "{error:#?}");
    assert!(main_still_returns(&source(RUNAWAY)));
    clean(&source(MAX_PARSE_DEPTH / 2));
}

#[test]
fn test_expression_nesting_array_literals_lambdas_and_unary_are_bounded() {
    for source in [
        body(&format!("let x = {};", wrapped("[", "1", "]", RUNAWAY))),
        body(&format!("let f = {}1;", "(a : i32) => ".repeat(RUNAWAY))),
        body(&format!("let x = {}1;", "-".repeat(RUNAWAY))),
        body(&format!("let x = {}0;", "true ? 1 : ".repeat(RUNAWAY))),
    ] {
        refusal(&source);
        assert!(main_still_returns(&source));
    }
}

/// A pattern nests inside a pattern: a struct field holds one. The
/// pattern parser re-enters itself without passing through an expression entry.
#[test]
fn test_expression_nesting_patterns_are_bounded() {
    let source = |n| {
        body(&format!(
            "match 1 {{ {} => 0, _ => 1 }}",
            wrapped("S { f: ", "1", " }", n)
        ))
    };
    refusal(&source(RUNAWAY));
    assert!(main_still_returns(&source(RUNAWAY)));
    clean(&source(MAX_PARSE_DEPTH / 2));
}

/// `extern "C" extern "C" …` re-enters the base-type parser without passing
/// through the type entry that is bounded.
#[test]
fn test_expression_nesting_a_repeated_extern_marker_in_a_type_is_bounded() {
    let source = body(&format!(
        "let x : {}(i32) => i32 = 0;",
        "extern \"C\" ".repeat(RUNAWAY)
    ));
    // It may be refused here or by the grammar for an `extern` that names no
    // function; what it must not do is overflow, or earn an error per marker.
    let errors = parse(&source).1;
    assert!(errors.len() <= 2, "no cascade: {} errors", errors.len());
}

// ── Chains ───────────────────────────────────────────────────────────────────

fn chain(head: &str, link: &str, links: usize) -> String {
    body(&format!("let x = {head}{};", link.repeat(links)))
}

#[test]
fn test_chain_bound_operators_are_bounded() {
    for link in [" + 1", " && true", " as i64"] {
        bounded(
            MAX_EXPRESSION_CHAIN,
            |n| chain("1", link, n),
            "chain of operators, calls or suffixes is too long",
        );
    }
}

/// An operator that associates to the right nests instead of chaining: each
/// operand is one more recursion, so it is bounded by the expression depth.
#[test]
fn test_expression_nesting_right_associative_operators_are_bounded() {
    for link in [" ?? a", " = a"] {
        let source = body(&format!("x = a{};", link.repeat(RUNAWAY)));
        refusal(&source);
        assert!(main_still_returns(&source));
    }
}

#[test]
fn test_chain_bound_selectors_and_calls_are_bounded() {
    for link in [".m()", ".f", "[0]", "()", "?.f"] {
        bounded(
            MAX_EXPRESSION_CHAIN,
            |n| chain("a", link, n),
            "chain of operators, calls or suffixes is too long",
        );
    }
}

#[test]
fn test_chain_bound_array_type_suffixes_are_bounded() {
    bounded(
        MAX_EXPRESSION_CHAIN,
        |n| body(&format!("let x : i32{} = 0;", "[]".repeat(n))),
        "chain of operators, calls or suffixes is too long",
    );
}

/// A `do … while (cond);` refused inside its condition is discarded through its
/// own `;`, and the statement after it is read.
#[test]
fn test_statement_discard_of_a_do_while_ends_at_its_semicolon() {
    let source = |condition: String| {
        body(&format!(
            "do {{ }} while ({condition}); let after : i32 = 1;"
        ))
    };
    let chain = format!("1{}", " + 1".repeat(MAX_EXPRESSION_CHAIN + 1));
    for source in [
        source(chain.clone()),
        body(&format!(
            "@unroll(4) do {{ }} while ({chain}); let after : i32 = 1;"
        )),
        body(&format!(
            "defer do {{ }} while ({chain}); let after : i32 = 1;"
        )),
    ] {
        let errors = parse(&source).1;
        assert_eq!(errors.len(), 1, "{errors:#?}");
        assert!(main_still_returns(&source), "{source}");
    }
}

/// The element type of `new T[][]…[n]` folds the same chain as a written type, by
/// its own loop.
#[test]
fn test_chain_bound_array_allocation_element_suffixes_are_bounded() {
    bounded(
        MAX_EXPRESSION_CHAIN,
        |n| body(&format!("let x = new i32{}[1];", "[]".repeat(n))),
        "chain of operators, calls or suffixes is too long",
    );
}

/// A chain longer than any written by hand, and well inside the bound, is not
/// refused: the largest expression the repository's own programs write is far
/// shorter than this.
#[test]
fn test_chain_bound_admits_a_long_hand_written_expression() {
    clean(&chain("1", " + 1", MAX_EXPRESSION_CHAIN / 2));
    clean(&chain("a", ".m()", MAX_EXPRESSION_CHAIN / 2));
}

// ── The refusal's shape ──────────────────────────────────────────────────────

/// A refusal that is *signposted* is reported by a speculative parse instead of
/// being retried as another reading of the same text, which would repeat the
/// work at every level of the nest.
#[test]
fn test_nesting_refusals_are_signposted_errors() {
    for source in [
        nest("{ ", " }", MAX_STATEMENT_DEPTH + 4),
        body(&format!("let x = {};", wrapped("(", "1", ")", RUNAWAY))),
        chain("1", " + 1", MAX_EXPRESSION_CHAIN + 4),
    ] {
        let error = refusal(&source);
        assert!(error.hint.is_some());
    }
}
