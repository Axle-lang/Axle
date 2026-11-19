//! One property: **every local a body reads is bound inside that body.**
//!
//! `HirBlock::bound_locals` is the answer a pass consults before moving code
//! above a binder (a loop-invariant hoist, a prefetch at the head of a loop
//! body). A binder form it does not name is a name such a pass would carry
//! above its declaration, where codegen has no slot for it. So every
//! `compile_pass` sample is analysed whole, and each `Local` read in a
//! function body must be one the body binds.

mod support;

use std::collections::HashSet;
use std::fs;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, LocalId};

use axle_sema::{analyze_recovering, AnalyzeOptions};

/// Fewer reads than this across the corpus means the harness stopped reaching
/// the bodies, and a pass over nothing would read as green.
const READ_FLOOR: usize = 10_000;

/// Every local a subtree reads.
#[derive(Default)]
struct Reads {
    locals: Vec<LocalId>,
}

impl HirVisit for Reads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(local) = &expr.kind {
            self.locals.push(*local);
        }
        walk_hir_expr(self, expr);
    }
}

#[test]
fn test_corpus_every_local_a_body_reads_is_bound_by_the_body() {
    let meta = support::stdlib_metadata();
    let mut reads = 0usize;
    let mut unbound = Vec::new();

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
        let (hir, _errors) = analyze_recovering(&program, AnalyzeOptions::with_stdlib(&meta));
        for f in hir.functions.iter().filter(|f| f.holds_a_body()) {
            let bound: HashSet<LocalId> = f.body.bound_locals();
            let mut found = Reads::default();
            found.visit_block(&f.body);
            reads += found.locals.len();
            if let Some(local) = found.locals.iter().find(|local| !bound.contains(local)) {
                unbound.push(format!("  {name}: `{}` reads {local:?}", f.name));
            }
        }
    }

    assert!(
        reads >= READ_FLOOR,
        "only {reads} local reads were inspected; the harness no longer reaches the corpus"
    );
    assert!(
        unbound.is_empty(),
        "a body reads a local no binder of the body names, so `bound_locals` misses a binder form:\n{}",
        unbound.join("\n")
    );
}
