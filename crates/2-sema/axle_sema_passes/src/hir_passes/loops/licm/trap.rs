//! Which functions may abort the program, so a pure call to one is not carried
//! past a guard or into a loop that runs zero times.
//!
//! Entry: the whole program, before any loop is rewritten. Exit: the set of
//! functions whose body holds an operation that can trap (a division or
//! remainder the stamps do not clear, an exact `+ - *` or negation no analysis
//! proved to fit, under the plain-operator policy) or that calls a function in
//! the set or a callee it cannot name.
//!
//! No per-function trap fact is stamped on the HIR, so the set is derived from
//! the same per-operation questions the arithmetic hoist asks
//! ([`axle_hir::expr::HirArithBinary::can_trap`]). A purity verdict of
//! `MemoryEffect::None` already excludes an index or a dereference. A native
//! callee has no body to scan and is taken at its declared purity.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::verdict::ArithOverflow;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// What one function body does that can abort, or hands off to.
#[derive(Default)]
struct BodyScan {
    /// The body holds a trapping operation, or a call to a callee it cannot name.
    traps: bool,
    /// The top-level functions the body calls.
    callees: Vec<FunctionId>,
}

impl HirVisit for BodyScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::ArithBinary(binary) if binary.can_trap() => self.traps = true,
            HirExprKind::Unary(unary)
                if matches!(unary.op, UnaryOp::Neg)
                    && expr.ty.is_integer()
                    && unary
                        .exactness
                        .can_trap_under(ArithOverflow::PLAIN_OPERATOR) =>
            {
                self.traps = true;
            }
            HirExprKind::Call(call) => match call.target.referenceable_function_id() {
                Some(callee) => self.callees.push(callee),
                None => self.traps = true,
            },
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The functions that may abort: those whose body holds a trapping operation,
/// closed under "calls a function in the set". The closure is a fixpoint, so a
/// chain of wrappers around a dividing function is caught at every link.
pub(super) fn functions_that_may_trap(program: &HirProgram) -> HashSet<FunctionId> {
    let scans: Vec<(FunctionId, BodyScan)> = program
        .iter_user_functions()
        .map(|function| {
            let mut scan = BodyScan::default();
            scan.visit_block(&function.body);
            (function.id, scan)
        })
        .collect();

    let mut may_trap: HashSet<FunctionId> = scans
        .iter()
        .filter(|(_, scan)| scan.traps)
        .map(|(id, _)| *id)
        .collect();

    loop {
        let known = may_trap.len();
        for (id, scan) in &scans {
            if scan.callees.iter().any(|callee| may_trap.contains(callee)) {
                may_trap.insert(*id);
            }
        }
        if may_trap.len() == known {
            return may_trap;
        }
    }
}
