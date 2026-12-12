//! Candidate discovery: which `let x : String = <producer>` declarations bind a
//! buffer this scope freshly owns, before any disqualifier runs.

use std::collections::HashSet;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use super::super::launch_result::AwaitedValues;
use super::facts::OwnedStringFacts;

/// Walk the body once to find every `let x : String = <owning producer>`
/// declaration ([`produces_owned_string`]: a native `String` call, an
/// owned-returning user fn/method, a `+` concat, or an awaited
/// `Future<String>` whose launch is proven) and record the LocalId. Catches
/// the candidate set without committing — disqualification (reassignment /
/// return) happens in a second pass.
pub(super) fn collect_candidates(
    f: &HirFunction,
    facts: &OwnedStringFacts,
    out: &mut HashSet<u32>,
) {
    struct Collector<'a> {
        facts: &'a OwnedStringFacts,
        awaited: &'a AwaitedValues<'a>,
        out: &'a mut HashSet<u32>,
    }
    impl<'a> HirVisit for Collector<'a> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if matches!(decl.ty, HirType::String) {
                    if let Some(init) = decl.init.as_ref() {
                        if produces_owned_string_in(init, self.facts, self.awaited) {
                            self.out.insert(decl.local.0);
                        }
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let awaited = AwaitedValues::of(f, facts.result_proofs());
    let mut c = Collector {
        facts,
        awaited: &awaited,
        out,
    };
    walk_hir_block(&mut c, &f.body);
}

/// `true` when `expr` allocates a fresh `String` buffer this scope owns:
/// a `+` concatenation (the concat runtime always mallocs fresh), a call
/// to a native `String` shim, a call to a user function proven to transfer
/// ownership of its result (`returns_owned_string`), or an `await` /
/// `.timeout(ms)` of a launch proven to hand its `String` over. The
/// disqualifier pass still excludes any such local that is reassigned or
/// returned, so the buffer is freed exactly once.
///
/// The callee is resolved through [`OwnershipFacts::resolve`], so a
/// static-method native (`I64::toString`, dispatched as a `Method`
/// target) is recognised exactly like a free-function shim — both own the
/// buffer they return. An unresolvable target (trait method / builtin /
/// lambda) conservatively does not qualify: a missed owned temp leaks
/// (memory-safe), never a double-free.
///
/// Awaiting a `Future<String>` hands the awaiter the buffer its launch
/// returned — the async analogue of `let s = f()`, and owned under the same
/// proof: an `async fn : string` or a task whose target is proven to mint
/// its string, or a native `readAsync : Future<string>`. A launch whose
/// target may hand back a string someone else holds (`return self.name;`)
/// leaves the awaited value unflagged: freeing it would release the
/// holder's buffer. Here only a launch written at the `await` is followed;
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
