//! The size a body reaches once every `alwaysinline` callee has been folded
//! into it.
//!
//! LLVM's cost model sees a body after its `alwaysinline` callees have landed in
//! it, so that is the size worth suggesting on. A body's own count is not it: a
//! statement calling an `Always` callee does not stay one statement, and neither
//! do that callee's own `Always` calls. The two diverge without limit —
//! `hashStringSeeded` reads as 14 statements and arrives as 124.
//!
//! The traversal is [`accumulate_transitive`]; what lives here is the domain
//! half — a function's own statement count, its concrete `call` edges, and the
//! `Always` test that decides whether a callee's body arrives in its caller.
//!
//! The count drives the `Hint` tier only. It cannot drive `Always`: at `-O0`
//! nothing but `always-inline` runs, so every body whose expansion is
//! pathological is still one `-O0` wants folded — measured, withdrawing
//! `StringBuilder.append` (own 6, expanded 17) cost `churn` 157%.
//!
//! Which way it errs: towards a **larger** count, so towards fewer `Hint`
//! stamps. A cycle or an unresolved call contributes nothing.

use axle_common::limits::INLINE_ALWAYS_STMT_THRESHOLD;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt,
};
use axle_sema_kernel::dataflow::transitive::accumulate_transitive;
use std::collections::{HashMap, HashSet};

/// Per-function expanded statement count.
pub(super) type ExpandedSizes = HashMap<FunctionId, usize>;

/// Compute the expanded size of every function in `program`. `recursive` is the
/// direct-call cycle set, whose members are never folded into a caller —
/// `alwaysinline` on one is an LLVM hard error.
pub(super) fn expanded_sizes(
    program: &HirProgram,
    recursive: &HashSet<FunctionId>,
) -> ExpandedSizes {
    let fns = &program.functions;
    let index_of: HashMap<FunctionId, usize> =
        fns.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    let own: Vec<usize> = fns.iter().map(|f| own_size(&f.body)).collect();
    let succ: Vec<Vec<usize>> = fns
        .iter()
        .map(|f| direct_callees(program, f, &index_of))
        .collect();

    let totals = accumulate_transitive(&own, &succ, |i, _| match fns.get(i) {
        Some(f) => folds_into_caller(f, recursive),
        None => false,
    });
    fns.iter().map(|f| f.id).zip(totals).collect()
}

/// `true` when `f`'s body lands in every caller — the `Always` tier of
/// [`super::inline_decision::decide`], asked of a callee.
///
/// Mirrored rather than called, because the decision asks about the function
/// under judgement while this asks whether one callee's body arrives in one
/// caller. Both read the body's own count, so this answer does not depend on the
/// accumulation it feeds: the traversal sums, it does not iterate to a fixpoint.
fn folds_into_caller(f: &HirFunction, recursive: &HashSet<FunctionId>) -> bool {
    if f.is_native || f.is_async || f.uses_arena || recursive.contains(&f.id) {
        return false;
    }
    own_size(&f.body) <= INLINE_ALWAYS_STMT_THRESHOLD
}

/// A body's own statements, at every nesting depth. Rides `HirVisit` so a new
/// `HirStmtKind` is counted automatically (CONV-028).
fn own_size(body: &HirBlock) -> usize {
    let mut c = StmtCounter { count: 0 };
    walk_hir_block(&mut c, body);
    c.count
}

struct StmtCounter {
    count: usize,
}

impl HirVisit for StmtCounter {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.count += 1;
        walk_hir_stmt(self, stmt);
    }
}

/// Every concrete `call` edge out of `f`, as node indices and **with
/// multiplicity** — a callee invoked twice is folded in twice, so it is charged
/// twice. Same edge set [`super::call_graph`] builds its cycles from: a vtable
/// slot, a function value or a cross-module import is called through a value, so
/// no body arrives at the site.
fn direct_callees(
    program: &HirProgram,
    f: &HirFunction,
    index_of: &HashMap<FunctionId, usize>,
) -> Vec<usize> {
    let mut s = Edges {
        program,
        index_of,
        out: Vec::new(),
    };
    walk_hir_block(&mut s, &f.body);
    s.out
}

struct Edges<'a> {
    program: &'a HirProgram,
    index_of: &'a HashMap<FunctionId, usize>,
    out: Vec<usize>,
}

impl HirVisit for Edges<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if matches!(
                call.target,
                HirCallTarget::Function(_) | HirCallTarget::Method { .. }
            ) {
                if let Some(&i) = self
                    .program
                    .resolve_call_fid(&call.target)
                    .and_then(|fid| self.index_of.get(&fid))
                {
                    self.out.push(i);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}
