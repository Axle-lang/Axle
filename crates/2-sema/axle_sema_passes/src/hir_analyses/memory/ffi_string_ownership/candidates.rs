//! Candidate discovery: which `let x : String = <producer>` declarations bind a
//! buffer this scope freshly owns, before any disqualifier runs.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use super::super::launch_result::AwaitedValues;
use super::facts::OwnedStringFacts;

/// Every local declared `let x : String = <owning producer>`
/// ([`produces_owned_string`]), before any is disqualified.
pub(super) fn collect_candidates(f: &HirFunction, facts: &OwnedStringFacts) -> HashSet<LocalId> {
    let awaited = AwaitedValues::of(f, facts.result_proofs());
    let mut walk = Collector {
        facts,
        awaited: &awaited,
        found: HashSet::new(),
    };
    walk_hir_block(&mut walk, &f.body);
    walk.found
}

struct Collector<'a> {
    facts: &'a OwnedStringFacts,
    awaited: &'a AwaitedValues<'a>,
    found: HashSet<LocalId>,
}

impl HirVisit for Collector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let owns_its_value = matches!(decl.ty, HirType::String)
                && decl
                    .init
                    .as_ref()
                    .is_some_and(|init| produces_owned_string_in(init, self.facts, self.awaited));
            if owns_its_value {
                self.found.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether `expr` allocates a fresh `String` buffer this scope owns: a `+`
/// concatenation, a call to a native `String` shim or to a user function proven
/// to transfer its result, or an `await` of a launch proven to hand its `String`
/// over.
///
/// A target nothing resolves (a trait method, a function value) does not
/// qualify: a missed buffer leaks, a wrongly claimed one is freed twice. A
/// launch that may hand back a string someone else holds (`return self.name;`)
/// does not either. Only a launch written at the `await` is followed here;
/// [`collect_candidates`] follows a handle through the function's locals.
pub(crate) fn produces_owned_string(expr: &HirExpr, facts: &OwnedStringFacts) -> bool {
    produces_owned_string_in(expr, facts, &AwaitedValues::untraced(facts.result_proofs()))
}

/// [`produces_owned_string`], following an awaited handle through what
/// `awaited` knows of the function's locals.
fn produces_owned_string_in(
    expr: &HirExpr,
    facts: &OwnedStringFacts,
    awaited: &AwaitedValues<'_>,
) -> bool {
    match &expr.kind {
        HirExprKind::StringConcat { .. } => true,
        HirExprKind::Call(call) => facts
            .producers
            .call_returns_owned(&call.target, &facts.ownership),
        HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
            matches!(expr.ty, HirType::String) && awaited.awaited_owned(expr)
        }
        _ => false,
    }
}
