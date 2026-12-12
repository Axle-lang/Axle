//! A concatenation is a join, never an alias: it always has two parts or more.
//!
//! A one-part `StringConcat` would be its part, so a lone interpolated operand
//! (`"${n}"`) would be the stringified temporary itself, released once under each
//! name; codegen refuses such a join. The end-to-end sample sees the crash; this
//! reads the HIR the real front end produced.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use super::analyze_code;

#[derive(Default)]
struct Concats {
    widths: Vec<usize>,
}

impl HirVisit for Concats {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::StringConcat { parts } = &expr.kind {
            self.widths.push(parts.len());
        }
        walk_hir_expr(self, expr);
    }
}

fn concat_widths(source: &str) -> Vec<usize> {
    let program = analyze_code(source).expect("the fixture compiles");
    let main: &HirFunction = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture defines main");
    let mut found = Concats::default();
    walk_hir_function(&mut found, main);
    found.widths
}

#[test]
fn test_lone_interpolated_operand_is_a_two_part_join() {
    let widths =
        concat_widths("fn main() : i32 { let n : i32 = 4; let s : string = \"${n}\"; return 0; }");
    assert!(
        !widths.is_empty() && widths.iter().all(|w| *w >= 2),
        "a one-part concat aliases its operand, got {widths:?}"
    );
}

#[test]
fn test_interpolation_with_text_keeps_its_parts() {
    let widths = concat_widths(
        "fn main() : i32 { let n : i32 = 4; let s : string = \"n=${n}\"; return 0; }",
    );
    assert_eq!(widths, vec![2]);
}
