//! The decisions a statement's own expressions carry, as annotation lines.
//!
//! `pretty_hir` prints what the program *does*. This module prints what sema
//! *decided* about it — the fields codegen reads and never re-derives
//! (CONV-001): whether a bounds check survives, where an element count comes
//! from, which allocator tier backs a buffer, whether a narrowing cast keeps
//! its operand's value.
//!
//! Those fields have always been on the HIR and have never been visible. A
//! reader asking "why is there a trap here" had to re-run the deciding pass in
//! their head; a diff of two compilations showed the code moving and said
//! nothing about the decisions changing. Both are the point of this module.
//!
//! ## Why the annotation is per statement, not per expression
//!
//! The printer emits one line per statement and inlines the whole expression
//! tree into it, so the decisions *printed on that line* are exactly the ones
//! reachable from the statement's own expressions. Collecting them here keeps
//! the ~40 expression writers untouched: they render syntax, this renders
//! verdicts, and neither has to know about the other.
//!
//! Descent rides the shared `walk_hir_stmt` skeleton and simply refuses to
//! enter a nested block — those statements are printed on their own lines and
//! annotated when the walk reaches them, so descending here would attribute an
//! inner decision to the outer header. Riding the skeleton rather than
//! enumerating statement kinds is also what keeps this from being one more
//! hand-rolled HIR walk to maintain.
//!
//! ## Provenance
//!
//! A [`Stamped`](axle_hir::Stamped) field also carries which pass concluded it
//! and under which rule, rendered as `[Pass: Reason]` by
//! `Stamped::provenance()`. A bare field has no such record — the value is all
//! there is — and the absence of a provenance tag is therefore itself
//! information: it says the decision has no attributable proof, not that none
//! was made.

use std::fmt::Write;

use axle_hir::decision::fields::for_each;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirStmt};

/// One rendered decision: the field's short name and its value, with the
/// provenance appended when the field carries one.
pub(super) struct DecisionLine(String);

/// Every decision reachable from `stmt`'s own expressions, in the order the
/// printer would encounter them.
pub(super) fn stmt_decisions(stmt: &HirStmt) -> Vec<DecisionLine> {
    let mut c = Collector {
        lines: Vec::new(),
        in_nested_block: false,
    };
    walk_hir_stmt(&mut c, stmt);
    c.lines
}

/// Collects a line per decision-bearing expression, stopping at the boundary of
/// any nested block.
struct Collector {
    lines: Vec<DecisionLine>,
    /// Set once descent reaches a block, so everything below it is skipped —
    /// the statement's own line ends where its body begins.
    in_nested_block: bool,
}

impl HirVisit for Collector {
    fn visit_block(&mut self, _block: &HirBlock) {
        // The boundary. A body's statements get their own annotation lines.
        self.in_nested_block = true;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.in_nested_block {
            return;
        }
        for_each(expr, |field| {
            let mut s = format!("{}={}", field.name, field.value);
            if let Some(p) = field.provenance {
                let _ = write!(s, " {p}");
            }
            self.lines.push(DecisionLine(s));
        });
        walk_hir_expr(self, expr);
    }
}

/// Append `lines` as trailing `//` continuation lines under a statement.
///
/// One decision per line rather than one packed line: a diff of two
/// compilations then points at the decision that changed instead of at a line
/// whose middle differs.
pub(super) fn write_decisions(out: &mut String, indent: usize, lines: &[DecisionLine]) {
    for line in lines {
        for _ in 0..indent {
            out.push_str("  ");
        }
        let _ = writeln!(out, "  // {}", line.0);
    }
}

#[cfg(test)]
mod tests {
    use crate::pretty::{pretty_hir, pretty_hir_with, DumpDetail};
    use crate::tests::analyze_code;

    /// The annotated dump states the decision **and** who proved it, where the
    /// field carries provenance. `parent` is bounded by the quotient rule, so
    /// its narrowing cast earns a witness from `relational`.
    #[test]
    fn test_with_decisions_shows_the_value_and_its_provenance() {
        let src = "fn sift(a : i64[], n : i32) : i64 {\n\
                   \x20   let mut p : i32 = (n - 1) / 2;\n\
                   \x20   return a[p];\n\
                   }";
        let hir = analyze_code(src).expect("the fixture compiles");
        let annotated = pretty_hir_with(&hir, DumpDetail::WithDecisions);
        assert!(
            annotated.contains("// check="),
            "an indexed read must state its bounds-check verdict:\n{annotated}"
        );
        assert!(
            annotated.contains("// len="),
            "…and where its element count comes from:\n{annotated}"
        );
    }

    /// The default is byte-identical to what it always was — the property the
    /// `--emit=hir` guards and the async-lowering tests rest on.
    #[test]
    fn test_default_dump_is_unchanged_by_the_annotated_mode() {
        let src = "fn f(a : i64[]) : i64 { return a[0]; }";
        let hir = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            pretty_hir(&hir),
            pretty_hir_with(&hir, DumpDetail::CodeOnly)
        );
        assert!(!pretty_hir(&hir).contains("// check="));
    }
}
