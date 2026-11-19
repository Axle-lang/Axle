//! One property: **every owned allocation of every `compile_pass` sample leaves
//! `drop_insertion` with exactly one release verdict, and none is a refusal.**
//!
//! `drop_insertion` closes each function's decision table against the
//! allocations of its body and reports a site with no verdict, a second
//! verdict and a refused verdict as an internal error (`E0001`) at the
//! allocation. A `compile_pass` sample carries no error, so an `E0001` here is
//! an allocation some producer stopped deciding for.
//!
//! The floor counts the allocations the corpus reaches, so a harness that
//! stopped analysing samples cannot pass on an empty set.

mod support;

use std::fs;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{AllocationShape, HirExpr, HirExprKind, HirProgram};

use axle_sema::{analyze_recovering, AnalyzeOptions, ErrorCode};

/// Fewer allocation nodes than this across the corpus means the harness no
/// longer reaches the samples that allocate.
const ALLOCATION_FLOOR: usize = 1000;

/// Counts the nodes that allocate owned storage.
#[derive(Default)]
struct AllocationCount {
    nodes: usize,
}

impl HirVisit for AllocationCount {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let owned_object_or_buffer = matches!(
            expr.allocation_shape(),
            Some(AllocationShape::Object | AllocationShape::ArrayBuffer)
        );
        let in_a_tier = matches!(
            expr.kind,
            HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_) | HirExprKind::SharedAlloc(_)
        );
        if owned_object_or_buffer || in_a_tier {
            self.nodes += 1;
        }
        walk_hir_expr(self, expr);
    }
}

fn allocations_in(program: &HirProgram) -> usize {
    let mut count = AllocationCount::default();
    for function in &program.functions {
        count.visit_function(function);
    }
    count.nodes
}

#[test]
fn test_corpus_every_owned_allocation_has_one_release_verdict() {
    let meta = support::stdlib_metadata();
    let mut allocations = 0usize;
    let mut refused = Vec::new();

    for (name, path) in support::collect_samples() {
        if support::expect_pass(&name) != Some(true) {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(tokens) = axle_lexer::tokenize(&source) else {
            continue;
        };
        let Ok(program) = axle_parser::parse(tokens) else {
            continue;
        };
        let (hir, errors) = analyze_recovering(&program, AnalyzeOptions::with_stdlib(&meta));
        allocations += allocations_in(&hir);
        for error in errors.iter().filter(|e| e.code == ErrorCode::E0001) {
            refused.push(format!("  {name}: {}", error.message));
        }
    }

    assert!(
        allocations >= ALLOCATION_FLOOR,
        "only {allocations} allocation nodes were reached; the harness no longer \
         analyses the corpus"
    );
    assert!(
        refused.is_empty(),
        "an owned allocation reached the end of `drop_insertion` with no verdict, or a \
         refused one:\n{}",
        refused.join("\n")
    );
}
