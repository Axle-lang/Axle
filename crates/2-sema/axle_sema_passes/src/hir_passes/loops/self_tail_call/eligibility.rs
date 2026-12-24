//! The gates a function must pass before [`super::transform`] may rewrite it,
//! and the two shape questions they rest on.
//!
//! Read-only by construction: nothing here mutates the function it is asked
//! about, so a caller can consult the gates in any order without a state to
//! keep in step. Which way a gate runs is stated on each — they are all
//! conservative, since a refused rewrite costs a stack frame per call while a
//! wrong one changes what the program computes.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{HirFunctionKind, ParamPassing};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::query::control_flow::TailExpression;
use axle_hir::stmt::{HirBlock, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Structural gates (see the module doc). Cheap checks first.
pub(super) fn is_eligible(f: &HirFunction) -> bool {
    matches!(
        f.kind,
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. }
    ) && !f.is_machine()
        && f.body.result.is_none()
        && f.params.iter().all(is_tre_shadowable)
        && f.body.terminates(TailExpression::Exits)
}

/// `true` when a parameter can live in a mutable shadow local that the
/// loop reassigns once per iteration.
///
/// The bar is that reassigning the shadow must be a plain value copy.
/// A by-value scalar carries no ownership at all, so it always qualifies.
/// Otherwise the deciding fact is the parameter's **ownership**, not its
/// type: a class-typed parameter is spelled `HeapOwned(User(..))` whether
/// the callee borrows it or owns it, so the type alone cannot tell a
/// borrowed tree node from an owned one. `OwnershipKind::retains_argument`
/// is that fact — when it is false the callee never had to release the
/// referent, and overwriting the shadow with the next iteration's pointer
/// is exactly what the recursive call would have passed. When it is true
/// (`own`), the callee is responsible for the referent and silently
/// overwriting the shadow would leak it.
///
/// This is what turns a tail-recursive walk over a borrowed tree or list
/// — the idiomatic `fn walk(node : Tree, acc : i32)` — from O(depth)
/// stack frames into an O(1) loop.
///
/// A by-address parameter is the caller's storage, not a value: the shadow
/// would hold a copy and every later iteration would write it, not the place
/// the first call was handed.
pub(super) fn is_tre_shadowable(p: &HirParameter) -> bool {
    p.passing == ParamPassing::ByValue
        && (p.ty.is_by_value_scalar() || !p.ownership.retains_argument())
}

/// Whether `block` calls `self_id` anywhere at all — in tail position or not.
///
/// The opportunity predicate, and deliberately looser than the rewrite's own:
/// a self-call buried in the middle of the body is exactly the case a reader
/// wants explained, so it must reach the journal even though it is refused.
pub(super) fn calls_itself(block: &HirBlock, self_id: FunctionId) -> bool {
    struct Scan {
        want: FunctionId,
        found: bool,
    }
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                if matches!(c.target, HirCallTarget::Function(id) if id == self.want) {
                    self.found = true;
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan {
        want: self_id,
        found: false,
    };
    walk_hir_block(&mut scan, block);
    scan.found
}

/// The single value a block yields in tail position: its `result` tail
/// expression when the return value is a final expression (`{ …; f(n-1) }`),
/// otherwise the value of a lone trailing `Return(Some(_))`. `None` for an
/// empty block or a non-tail shape.
///
/// This names the tail value identically whether the source spelled an
/// explicit `return <expr>;` or left `<expr>` as the block's final
/// expression, so the driver treats the two spellings the same.
pub(super) fn single_tail_value(block: &HirBlock) -> Option<&HirExpr> {
    if let Some(result) = block.result.as_deref() {
        return Some(result);
    }
    // No tail expression: an empty block yields nothing; otherwise the block's
    // value is its trailing statement only when that is a `Return(Some(_))`.
    match block.stmts.last().map(|s| &s.kind) {
        Some(HirStmtKind::Return(Some(e))) => Some(e),
        _ => None,
    }
}
