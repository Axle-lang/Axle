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
//! pathological is still one `-O0` wants folded: withdrawing
//! `StringBuilder.append` (own 6, expanded 17) is a large regression on an
//! append-heavy program.
//!
//! Which way it errs: towards a **larger** count, so towards fewer `Hint`
//! stamps. A cycle or an unresolved call contributes nothing.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram};

use axle_sema_kernel::dataflow::transitive::accumulate_transitive;

use super::inline_decision;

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
    let own: Vec<usize> = fns.iter().map(|f| f.body.stmt_count()).collect();
    let succ: Vec<Vec<usize>> = fns
        .iter()
        .map(|f| direct_callees(program, f, &index_of))
        .collect();

    let totals = accumulate_transitive(&own, &succ, |i, _| match fns.get(i) {
        Some(f) => inline_decision::folds_into_caller(f, recursive),
        None => false,
    });
    fns.iter().map(|f| f.id).zip(totals).collect()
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
