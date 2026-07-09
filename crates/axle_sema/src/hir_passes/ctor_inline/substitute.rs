//! Constructor-body substitution for [`super`]. Given a cloned ctor
//! body and an allocation site's arguments, rewrite each statement so
//! `self` addresses the container local and each value parameter reads
//! its matching argument, then re-stamp fresh node ids.
//!
//! The whole-HIR mechanism (fresh-id re-stamping) is the shared
//! [`axle_hir::refresh_stmt_ids`] utility — this module owns only the
//! Axle-specific mapping (`self` / `Param` → local / argument).

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    refresh_stmt_ids, HirExpr, HirExprKind, HirStmt, LocalId, NodeIdAllocator, ParamId,
};

/// Rewrite `self` → `Local(container)` and each value parameter
/// `Param(k≥1)` → a clone of `args[k-1]` across every statement of the
/// cloned ctor body, then re-stamp fresh node ids on the result so the
/// program-wide id-uniqueness invariant holds after the splice.
///
/// `self_param` is the ctor's receiver id (index 0); `args` are the
/// allocation site's constructor arguments (self excluded), so ctor
/// param index `k` maps to `args[k-1]`. Arguments are the caller's
/// expressions — never re-substituted, only cloned — so the gate that
/// admits a site requires them pure (safe to duplicate / drop).
pub(super) fn substitute_ctor_body(
    body: &[HirStmt],
    self_param: ParamId,
    container: LocalId,
    args: &[HirExpr],
    ids: &mut NodeIdAllocator,
) -> Vec<HirStmt> {
    body.iter()
        .map(|stmt| {
            let mut cloned = stmt.clone();
            let mut subst = CtorSubst {
                self_param,
                container,
                args,
            };
            subst.visit_stmt(&mut cloned);
            // Fresh ids for the whole spliced statement — including the
            // cloned argument subtrees, which carried the caller's ids.
            refresh_stmt_ids(&mut cloned, ids);
            cloned
        })
        .collect()
}

/// The mapping visitor. Overrides only `visit_expr`: it rewrites the two
/// leaf shapes and stops descending into a substituted argument (whose
/// `Param` nodes belong to the *caller*, not the ctor).
struct CtorSubst<'a> {
    self_param: ParamId,
    container: LocalId,
    args: &'a [HirExpr],
}

impl HirVisitMut for CtorSubst<'_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        match &e.kind {
            // `self` — either the explicit receiver expression or a read
            // of the receiver parameter — becomes a read of the container
            // local. The node keeps its `HeapOwned<C>` type (self's type),
            // which is exactly the container local's type.
            HirExprKind::SelfExpr => {
                e.kind = HirExprKind::Local(self.container);
                return;
            }
            HirExprKind::Param(p) if *p == self.self_param => {
                e.kind = HirExprKind::Local(self.container);
                return;
            }
            // A value parameter reads its matching allocation argument.
            // Param index 0 is `self`; value params start at 1, so `k`
            // maps to `args[k-1]`. The argument replaces the whole node;
            // its own ids are re-stamped by the caller's `refresh_stmt_ids`.
            HirExprKind::Param(p) => {
                let k = p.0 as usize;
                if let Some(arg) = k.checked_sub(1).and_then(|i| self.args.get(i)) {
                    *e = arg.clone();
                    return;
                }
            }
            _ => {}
        }
        walk_hir_expr_mut(self, e);
    }
}
