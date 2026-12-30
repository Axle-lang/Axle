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

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};

use axle_hir::expr::{Binding, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_kernel::relational::{tighten, Dbc, DiffKey};

use crate::hir_analyses::relational::domain::terms::{Place, Term};
use crate::hir_analyses::relational::interproc::interface;
use crate::hir_analyses::relational::methods::MethodTable;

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
    accessors: &HashSet<FunctionId>,
    table: &MethodTable,
) -> Dbc {
    let mut facts = harvested.get(&site.node_id).cloned().unwrap_or_default();
    // An **integer-literal actual** pins its parameter exactly; the dataflow
    // harvest cannot (a literal is not a tracked term, so the site contributes
    // nothing). Since a precondition survives only when *every* site establishes
    // it, one such site sinks it — `f(h, n, 0)` beside `f(h, n, start)` costs `from >= 0`.
    for (pos, arg) in site.args.iter().enumerate() {
        let (Some(k), Some(param)) = (
            arg.as_int_literal(),
            interface::canonical_key(Term::Param(ParamId::new(pos as u32))),
        ) else {
            continue;
        };
        // `Param(pos) == k`, as the two difference edges that say so.
        tighten(&mut facts, DiffKey::new(param, 0), k);
        tighten(&mut facts, DiffKey::new(0, param), -k);
    }
    for size_pos in 0..site.args.len() {
        for recv_pos in 0..site.args.len() {
            if size_pos == recv_pos || !site.proves_size_eq(size_pos, recv_pos, accessors, table) {
                continue;
            }
            let (Some(hi), Some(lo)) = (
                interface::canonical_key(Term::Param(ParamId::new(size_pos as u32))),
                interface::canonical_key(Term::ContainerSize(Place::Param(ParamId::new(
                    recv_pos as u32,
                )))),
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
        accessors: &HashSet<FunctionId>,
        table: &MethodTable,
    ) -> bool {
        let (Some(size_arg), Some(container)) =
            (self.args.get(size_param), self.args.get(recv_param))
        else {
            return false;
        };
        let HirExprKind::Call(size_call) = &size_arg.kind else {
            return false;
        };
        let calls_a_length_accessor = table
            .callee(size_call)
            .is_some_and(|callee| accessors.contains(&callee));
        if !calls_a_length_accessor {
            return false;
        }
        let accessor_receiver = size_call.args.first().and_then(Binding::named_by);
        let container_binding = Binding::named_by(container);
        container_binding.is_some() && accessor_receiver == container_binding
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
                if let Some(fid) = self.table.callee(c) {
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
            visitor::walk_hir_stmt(&mut scan, s);
        }
        if let Some(r) = &f.body.result {
            scan.visit_expr(r);
        }
    }
}
