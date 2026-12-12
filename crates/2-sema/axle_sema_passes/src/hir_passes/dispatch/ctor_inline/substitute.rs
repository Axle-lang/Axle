//! Constructor-body substitution for [`super`] — the map, and nothing else.
//!
//! The walk, the refusal to descend into a grafted argument and the fresh-id
//! discipline are [`axle_hir::build::splice_stmts`]; what belongs here is the one
//! thing that makes this inliner different from the others: which leaf of a
//! constructor body addresses what at the allocation site.

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::build::{splice_stmts, LeafAction, SpliceMap};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::HirStmt;

impl CtorSubst<'_> {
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
    pub(super) fn splice_body(
        mut self,
        body: &[HirStmt],
        ids: &mut NodeIdAllocator,
    ) -> Vec<HirStmt> {
        splice_stmts(body, &mut self, ids)
    }
}

/// The mapping. Two leaf shapes, and everything else is left to the walk.
pub(super) struct CtorSubst<'a> {
    pub(super) self_param: ParamId,
    pub(super) container: LocalId,
    pub(super) args: &'a [HirExpr],
}

impl SpliceMap for CtorSubst<'_> {
    fn map_leaf(&mut self, e: &mut HirExpr) -> LeafAction {
        match &e.kind {
            // `self` — either the explicit receiver expression or a read
            // of the receiver parameter — becomes a read of the container
            // local. The node keeps its `HeapOwned<C>` type (self's type),
            // which is exactly the container local's type.
            HirExprKind::SelfExpr => {
                e.kind = HirExprKind::Local(self.container);
                LeafAction::Substituted
            }
            HirExprKind::Param(p) if *p == self.self_param => {
                e.kind = HirExprKind::Local(self.container);
                LeafAction::Substituted
            }
            // A value parameter reads its matching allocation argument.
            // Param index 0 is `self`; value params start at 1, so `k`
            // maps to `args[k-1]`.
            HirExprKind::Param(p) => {
                let k = p.0 as usize;
                match k.checked_sub(1).and_then(|i| self.args.get(i)) {
                    Some(arg) => {
                        *e = arg.clone();
                        LeafAction::Substituted
                    }
                    None => LeafAction::Descend,
                }
            }
            _ => LeafAction::Descend,
        }
    }
}
