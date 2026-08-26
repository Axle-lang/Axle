//! Which call arguments carry a proven interval no callee can act on.
//!
//! Entry: the program plus the tested-position table. Exit: the argument nodes
//! whose assume would be emitted for nothing — the callee never reads the
//! value in a way a bound could help.
//!
//! An unresolvable callee keeps every assume: with no body to read, nothing
//! has been shown to be inert, and dropping an assume on a guess is the
//! direction that loses a bound the optimiser could have used.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirNodeId, HirProgram};

use super::resolve_callee;

/// Every call-argument node carrying a proven interval whose callee cannot act
/// on it.
pub(super) fn inert_arguments(
    program: &HirProgram,
    tested: &HashMap<FunctionId, HashSet<u32>>,
) -> HashSet<HirNodeId> {
    let mut w = InertWalker {
        program,
        tested,
        out: HashSet::new(),
    };
    for f in &program.functions {
        walk_hir_block(&mut w, &f.body);
    }
    w.out
}

struct InertWalker<'a> {
    program: &'a HirProgram,
    tested: &'a HashMap<FunctionId, HashSet<u32>>,
    out: HashSet<HirNodeId>,
}

impl HirVisit for InertWalker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            // An unresolvable callee keeps every assume: with no body to read,
            // nothing has been shown to be inert.
            if let Some(callee) = resolve_callee(self.program, &call.target) {
                if let Some(callee_tested) = self.tested.get(&callee.id) {
                    for (k, arg) in call.args.iter().enumerate() {
                        if self.program.nonneg_values.contains_key(&arg.id)
                            && !callee_tested.contains(&(k as u32))
                        {
                            self.out.insert(arg.id);
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}
