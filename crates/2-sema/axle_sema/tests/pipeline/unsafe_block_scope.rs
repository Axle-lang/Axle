//! An `unsafe { … }` block that declares nothing is not a scope.
//!
//! The marker only raises the `unsafe` depth while its body is lowered. Left as a
//! nested block, the statements inside it are invisible to every analysis that
//! follows a definite path through a function body, so a buffer reassigned in it
//! looks conditional. A block that owns a binding keeps its shape, because the
//! binding's release is tied to the block's end.

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirStmtKind;

use super::analyze_code;

fn function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .expect("the fixture defines the function")
}

fn nested_blocks_in(source: &str) -> usize {
    let program = analyze_code(source).expect("the fixture compiles");
    function(&program, "assign")
        .body
        .stmts
        .iter()
        .filter(|stmt| matches!(stmt.kind, HirStmtKind::Block(_)))
        .count()
}

const MAIN: &str = "fn main() : i32 { return assign(1) - 1; }\n";

#[test]
fn test_unsafe_block_without_a_binding_joins_the_enclosing_statements() {
    let source = format!(
        "fn assign(n : i32) : i32 {{ var x : i32 = 0; unsafe {{ x = n; }} return x; }}\n{MAIN}"
    );
    assert_eq!(nested_blocks_in(&source), 0);
}

#[test]
fn test_unsafe_block_that_declares_a_binding_stays_a_block() {
    let source = format!(
        "fn assign(n : i32) : i32 {{ var x : i32 = 0; unsafe {{ let y : i32 = n; x = y; }} return x; }}\n{MAIN}"
    );
    assert_eq!(nested_blocks_in(&source), 1);
}
