//! Which call arguments lose their announcement: choosing them, then recording the
//! choice where codegen reads it.
//!
//! Entry: the program plus the per-parameter verdicts. Exit: [`inert_arguments`]
//! names the argument nodes whose assume would be emitted for nothing — the callee
//! was positively shown not to read the value in a way a bound could help — and
//! [`narrow_inert_arg_ranges`] narrows exactly those ranges.
//!
//! An unresolvable callee, a parameter the verdict table calls unknown, and a node
//! that cannot key a table all keep the assume: with nothing shown to be inert,
//! dropping an assume on a guess is the direction that loses a bound the optimiser
//! could have used. Deciding and stamping stay apart so the decision can be
//! re-derived without touching the program.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};
use axle_hir_core::verdict::ProvenRange;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit, HirVisitMut};

use super::verdict::ParamUses;

/// Every call-argument node carrying a proven interval whose callee cannot act on
/// it.
pub(super) fn inert_arguments(program: &HirProgram, uses: &ParamUses) -> HashSet<HirNodeId> {
    let mut walker = InertWalker {
        program,
        uses,
        out: HashSet::new(),
    };
    for f in &program.functions {
        walk_hir_block(&mut walker, &f.body);
    }
    walker.out
}

struct InertWalker<'a> {
    program: &'a HirProgram,
    uses: &'a ParamUses,
    out: HashSet<HirNodeId>,
}

impl InertWalker<'_> {
    /// A constructor target is not resolved: its allocation node's arguments are
    /// shifted by the implicit receiver, so a bound would be judged on a
    /// misaligned parameter row.
    fn record_inert_arguments(&mut self, call: &HirCallExpr) {
        let Some(callee) = self.program.resolve_call_fid(&call.target) else {
            return;
        };
        for (position, arg) in call.args.iter().enumerate() {
            let Ok(position) = u32::try_from(position) else {
                continue;
            };
            if self.carries_inert_bound(arg, callee, ParamId::new(position)) {
                self.out.insert(arg.id);
            }
        }
    }

    /// A node no minter issued shares its id with every other such node, so a
    /// verdict recorded under it would answer for all of them.
    fn carries_inert_bound(&self, arg: &HirExpr, callee: FunctionId, param: ParamId) -> bool {
        arg.id.names_one_node()
            && self.program.nonneg_values.contains_key(&arg.id)
            && self.uses.of(callee, param).withholds_assume()
    }
}

impl HirVisit for InertWalker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.record_inert_arguments(call);
        }
        walk_hir_expr(self, expr);
    }
}

/// Narrow every argument range named by `inert` from `Proven` to
/// [`ProvenRange::ProvenButInert`] — the bound stays, the announcement is
/// withheld.
///
/// Narrowing only, never restoring: `range` assigns each call's whole
/// `arg_ranges` list on the run that fills the set this pass filters, so an
/// argument dropped from `inert` gets its `Proven` back from there, and this
/// pass never has to reconstruct what it did not write.
pub(super) fn narrow_inert_arg_ranges(program: &mut HirProgram, inert: &HashSet<HirNodeId>) {
    if inert.is_empty() {
        return;
    }
    let mut narrower = InertNarrower { inert };
    for f in &mut program.functions {
        visitor::walk_hir_block_mut(&mut narrower, &mut f.body);
    }
}

struct InertNarrower<'a> {
    inert: &'a HashSet<HirNodeId>,
}

impl InertNarrower<'_> {
    /// Narrow the inert slots of one call. An absent or empty `arg_ranges` means
    /// nothing was proved at this call, and there is nothing to withhold.
    fn narrow_call(&self, call: &mut HirCallExpr) {
        // The argument ids are read before the summary is borrowed mutably.
        let ids: Vec<HirNodeId> = call.args.iter().map(|a| a.id).collect();
        let Some(site) = call.effect.site.as_mut() else {
            return;
        };
        let inert_slots = ids
            .iter()
            .zip(site.arg_ranges.iter_mut())
            .filter(|(id, _)| self.inert.contains(*id));
        for (_, slot) in inert_slots {
            if let ProvenRange::Proven(interval) = *slot {
                *slot = ProvenRange::ProvenButInert(interval);
            }
        }
    }
}

impl HirVisitMut for InertNarrower<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            self.narrow_call(call);
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}
