//! One call site — its actual arguments, and what it proves about them.
//!
//! Split from the entry-fact driver in [`super`] so that file holds the
//! *policy* (which functions may assume what, under which soundness gates) and
//! this one the *witness*: given a call, which difference relations over the
//! callee's canonical interface keys does it establish.
//!
//! Two sources, deliberately merged into one store rather than kept as parallel
//! channels the consumer would have to check separately:
//!
//! - the caller's **dataflow** harvest, which names only tracked terms; and
//! - the **syntax** itself, for actuals the caller's term vocabulary cannot
//!   name at all — an inline `f(v, v.size())`, and an integer literal.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirProgram,
};
use axle_sema_kernel::relational::{tighten, Dbc, DiffKey};

use crate::hir_analyses::relational::grow::MethodTable;
use crate::hir_analyses::relational::interface;
use crate::hir_analyses::relational::terms::{Place, Term};

/// One call site's proven relations over the callee's canonical interface keys:
/// what the caller's dataflow harvested, plus the relations the *syntax* alone
/// establishes.
///
/// The syntactic source matters because an actual written inline —
/// `f(v, v.size())` — is not a bare binding, so the caller's term vocabulary
/// never names it and the dataflow harvest sees nothing. Recognising the shape
/// here and emitting the edge keeps that knowledge in the **same** general store
/// the consumer queries, instead of a second parallel channel the consumer would
/// have to check separately.
pub(super) fn site_facts(
    site: &CallArgs,
    harvested: &HashMap<HirNodeId, Dbc>,
    accessors: &std::collections::HashSet<FunctionId>,
    table: &MethodTable,
) -> Dbc {
    let mut facts = harvested.get(&site.node_id).cloned().unwrap_or_default();
    // An **integer-literal actual** pins its parameter exactly. It needs saying
    // here because the dataflow harvest cannot: a literal is not a tracked term,
    // so the caller's key map never names it and the site contributes nothing
    // about that parameter — which, since a precondition survives only when
    // *every* site establishes it, is enough on its own to sink one. A `f(h, n,
    // 0)` beside a `f(h, n, start)` under `start >= 0` is exactly that shape, and
    // it costs the callee `from >= 0` — the base case of the lower-bound loop
    // invariant, and with it every bound resting on it.
    for (pos, arg) in site.args.iter().enumerate() {
        let (Some(k), Some(param)) = (
            arg.as_int_literal(),
            interface::canonical_key(Term::Param(pos as u32)),
        ) else {
            continue;
        };
        // `Param(pos) == k`, as the two difference edges that say so.
        tighten(&mut facts, DiffKey::new(param, 0), k as i128);
        tighten(&mut facts, DiffKey::new(0, param), -(k as i128));
    }
    for size_pos in 0..site.args.len() {
        for recv_pos in 0..site.args.len() {
            if size_pos == recv_pos || !site.proves_size_eq(size_pos, recv_pos, accessors, table) {
                continue;
            }
            let (Some(hi), Some(lo)) = (
                interface::canonical_key(Term::Param(size_pos as u32)),
                interface::canonical_key(Term::ContainerSize(Place::Param(recv_pos as u32))),
            ) else {
                continue;
            };
            tighten(&mut facts, DiffKey::new(hi, lo), 0);
        }
    }
    facts
}

/// A recorded call's argument expressions (owned clones so the borrow of
/// `program` ends after collection), plus the call's HIR id — the key the
/// dataflow proof source is aligned on.
pub(super) struct CallArgs {
    pub(super) args: Vec<HirExpr>,
    pub(super) node_id: HirNodeId,
}

impl CallArgs {
    /// `true` when the actual for `size_param` is exactly `actual[recv_param].size()`
    /// — a length-accessor call whose receiver is the very same bare binding as
    /// the container actual.
    fn proves_size_eq(
        &self,
        size_param: usize,
        recv_param: usize,
        accessors: &std::collections::HashSet<FunctionId>,
        table: &MethodTable,
    ) -> bool {
        let (Some(size_arg), Some(recv_arg)) =
            (self.args.get(size_param), self.args.get(recv_param))
        else {
            return false;
        };
        let HirExprKind::Call(c) = &size_arg.kind else {
            return false;
        };
        let Some(fid) = call_fid(c, table) else {
            return false;
        };
        if !accessors.contains(&fid) {
            return false;
        }
        // The accessor's receiver (arg 0) must be the same bare binding as the
        // container actual.
        matches!(
            (c.args.first().and_then(bare_binding), bare_binding(recv_arg)),
            (Some(a), Some(b)) if a == b
        )
    }
}

/// Record every direct call's arguments under its resolved callee.
pub(super) fn collect_call_sites(
    program: &HirProgram,
    table: &MethodTable,
    out: &mut HashMap<FunctionId, Vec<CallArgs>>,
) {
    struct Scan<'a> {
        table: &'a MethodTable,
        out: &'a mut HashMap<FunctionId, Vec<CallArgs>>,
    }
    impl HirVisit for Scan<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                if let Some(fid) = call_fid(c, self.table) {
                    self.out.entry(fid).or_default().push(CallArgs {
                        args: c.args.clone(),
                        node_id: e.id,
                    });
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan { table, out };
    for f in program.iter_user_functions() {
        for s in &f.body.stmts {
            axle_hir::visitor::walk_hir_stmt(&mut scan, s);
        }
        if let Some(r) = &f.body.result {
            scan.visit_expr(r);
        }
    }
}

fn call_fid(c: &HirCallExpr, table: &MethodTable) -> Option<FunctionId> {
    match &c.target {
        HirCallTarget::Function(fid) => Some(*fid),
        HirCallTarget::Method { class, method } => table.get(&(*class, *method)).copied(),
        _ => None,
    }
}

/// The `(Local|Param, id)` a bare binding names, as a stable comparison key.
fn bare_binding(e: &HirExpr) -> Option<(u8, u32)> {
    match &e.kind {
        HirExprKind::Local(id) => Some((0, id.0)),
        HirExprKind::Param(id) => Some((1, id.0)),
        _ => None,
    }
}
