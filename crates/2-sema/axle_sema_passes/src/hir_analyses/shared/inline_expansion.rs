//! The size a body reaches once every `alwaysinline` callee has been folded
//! into it.
//!
//! LLVM's cost model sees a body after its `alwaysinline` callees have landed in
//! it, so that is the size worth suggesting on. A body's own count is not it: a
//! statement calling an `Always` callee does not stay one statement, and neither
//! do that callee's own `Always` calls. The two diverge without limit.
//!
//! The traversal is [`accumulate_transitive`]; what lives here is the domain
//! half — a function's own statement count, its concrete `call` edges, and the
//! `Always` test that decides whether a callee's body arrives in its caller.
//!
//! The count drives the `Hint` tier. It reaches `Always` only through
//! [`over_budget`], and only for a body above the unconditional threshold: a
//! small body whose expansion is pathological still takes `Always`, and the
//! global budget is what stops it being offered at every site — withdrawing
//! `StringBuilder.append` from an append-heavy program's sites is a large
//! regression.
//!
//! Which way it errs: towards a **larger** count, so towards fewer `Hint`
//! stamps. A cycle or an unresolved call contributes nothing.

use std::collections::{HashMap, HashSet};

use axle_common::limits::{INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD, INLINE_GROWTH_BUDGET};
use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::InlineRequest;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_sema_kernel::dataflow::transitive::accumulate_transitive;

use crate::hir_analyses::inline_decision;

/// Per-function expanded statement count.
pub(in crate::hir_analyses) type ExpandedSizes = HashMap<FunctionId, usize>;

/// Compute the expanded size of every function in `program`. `unfoldable` names
/// the functions never folded into a caller whatever their size — the
/// direct-call cycle set (`alwaysinline` on one is an LLVM hard error) and,
/// once known, the bodies [`over_budget`] withdrew.
pub(in crate::hir_analyses) fn expanded_sizes(
    program: &HirProgram,
    unfoldable: &HashSet<FunctionId>,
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
        Some(f) => inline_decision::folds_into_caller(f, unfoldable),
        None => false,
    });
    fns.iter().map(|f| f.id).zip(totals).collect()
}

/// The functions whose fold into every caller would grow the program past
/// [`INLINE_GROWTH_BUDGET`]: a body above the unconditional threshold, not an
/// `@inline(always)` one, folded at more sites than its expanded size can pay for.
///
/// Read against `sizes` computed with every body under the size threshold
/// folded — an over-estimate of the final expansion, so the set errs towards
/// withdrawing a stamp, which costs a `-O0` call and never a size explosion.
pub(in crate::hir_analyses) fn over_budget(
    program: &HirProgram,
    recursive: &HashSet<FunctionId>,
    sizes: &ExpandedSizes,
) -> HashSet<FunctionId> {
    let fns = &program.functions;
    let index_of: HashMap<FunctionId, usize> =
        fns.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    let mut sites = vec![0usize; fns.len()];
    for f in fns {
        for callee in direct_callees(program, f, &index_of) {
            sites[callee] += 1;
        }
    }
    fns.iter()
        .zip(&sites)
        .filter(|(f, &n)| {
            let expanded = sizes
                .get(&f.id)
                .copied()
                .unwrap_or_else(|| f.body.stmt_count());
            f.inline_request != InlineRequest::Always
                && f.body.stmt_count() > INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD
                && inline_decision::folds_into_caller(f, recursive)
                && expanded.saturating_mul(n.saturating_sub(1)) > INLINE_GROWTH_BUDGET
        })
        .map(|(f, _)| f.id)
        .collect()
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
