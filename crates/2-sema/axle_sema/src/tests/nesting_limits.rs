//! The deepest tree the parser admits must be one sema can read on the smallest
//! stack Axle ships on.
//!
//! The parser refuses a nest or a chain past `MAX_STATEMENT_DEPTH`,
//! `MAX_PARSE_DEPTH` and `MAX_EXPRESSION_CHAIN`. Those bounds are only worth their
//! numbers if what they admit does not overflow the readers that come after, and
//! sema's lowering is the heaviest of them. A stack overflow is not a panic: it
//! aborts the process, so the failure of this test is the test binary dying, which
//! is the failure a user would see.
//!
//! Each family is built at the bound, and then all of them at once: the worst
//! program the parser accepts is the one that spends every budget in one place.

use axle_common::limits::{MAX_EXPRESSION_CHAIN, MAX_PARSE_DEPTH, MAX_STATEMENT_DEPTH};
use axle_lexer::tokenize;
use axle_parser::parse;

use super::analyze_code;

/// The Windows main thread's stack, the smallest one a compiler entry point runs
/// on (the language server and the MCP server run on larger worker stacks).
const SMALLEST_STACK_BYTES: usize = 1 << 20;

/// Parse and analyse `source` on a stack of [`SMALLEST_STACK_BYTES`]. The parse must
/// accept it — a refused program would prove nothing about the readers — and the
/// analysis may answer with diagnostics, since only surviving it is being asked.
fn survives_on_the_smallest_stack(source: String) {
    let outcome = std::thread::Builder::new()
        .stack_size(SMALLEST_STACK_BYTES)
        .spawn(move || {
            let tokens = tokenize(&source).expect("the program lexes");
            assert!(
                parse(tokens).is_ok(),
                "the deepest admitted program must parse"
            );
            let _ = analyze_code(&source);
        })
        .expect("a thread of that size can be spawned")
        .join();
    assert!(outcome.is_ok(), "sema panicked on an admitted program");
}

fn program(statements: &str) -> String {
    format!("class K {{ pub n : i32; pub f : K; constructor() {{ self.n = 0; }} pub fn me(self) : K {{ return self; }} }}\nfn main() : i32 {{ {statements} return 0; }}")
}

const DEEPEST_NEST: usize = MAX_STATEMENT_DEPTH - 1;

fn nested(open: &str, close: &str) -> String {
    format!(
        "{}let x : i32 = 1;{}",
        open.repeat(DEEPEST_NEST),
        close.repeat(DEEPEST_NEST)
    )
}

#[test]
fn test_nesting_limits_the_deepest_block_nest_survives_sema() {
    survives_on_the_smallest_stack(program(&nested("{ ", " }")));
    survives_on_the_smallest_stack(program(&nested("if (true) { ", " }")));
    survives_on_the_smallest_stack(program(&nested("while (true) { ", " }")));
    survives_on_the_smallest_stack(program(&nested("for (i of 0..3) { ", " }")));
    survives_on_the_smallest_stack(program(&nested("match 1 { _ => { ", " } }")));
}

#[test]
fn test_nesting_limits_the_longest_else_if_ladder_survives_sema() {
    survives_on_the_smallest_stack(program(&format!(
        "let c = true; if (c) {{ }} {}",
        "else if (c) { } ".repeat(DEEPEST_NEST)
    )));
}

#[test]
fn test_nesting_limits_the_longest_chains_survive_sema() {
    let longest = MAX_EXPRESSION_CHAIN;
    survives_on_the_smallest_stack(program(&format!("let x = 1{};", " + 1".repeat(longest))));
    survives_on_the_smallest_stack(program(&format!(
        "let k = new K(); let m = k{};",
        ".me()".repeat(longest)
    )));
    survives_on_the_smallest_stack(program(&format!(
        "let k = new K(); let m = k{};",
        ".f".repeat(longest)
    )));
    survives_on_the_smallest_stack(program(&format!(
        "let s = \"a\"{};",
        " + \"a\"".repeat(longest)
    )));
}

/// Every budget spent at once: the deepest statement nest, around the deepest
/// expression nest, around the longest chain.
#[test]
fn test_nesting_limits_every_budget_spent_at_once_survives_sema() {
    let parens = MAX_PARSE_DEPTH / 2;
    let chain = format!("1{}", " + 1".repeat(MAX_EXPRESSION_CHAIN));
    let innermost = format!(
        "let x : i32 = {}{}{};",
        "(".repeat(parens),
        chain,
        ")".repeat(parens)
    );
    let source = program(&format!(
        "{}{}{}",
        "if (true) { ".repeat(DEEPEST_NEST - 1),
        innermost,
        " }".repeat(DEEPEST_NEST - 1)
    ));
    survives_on_the_smallest_stack(source);
}
