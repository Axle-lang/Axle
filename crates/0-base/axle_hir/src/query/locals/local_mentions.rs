//! Which locals a subtree names, read or written.
//!
//! The question an ordering proof asks: "is this binding touched anywhere after
//! that point?". A read, a direct rebind and a capture answer it alike, so all
//! three count; a write *through* a binding (`b[i] = …`, `b.f = …`) reaches the
//! binding as a read of its receiver and counts that way.
//!
//! Entry: any expression or statement. Exit: the set of local ids, or whether one
//! is among them.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use crate::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use crate::query::Probe;
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

/// Hands `on_mention` every local the walk meets, once per appearance.
struct Mentions<OnMention> {
    on_mention: OnMention,
}

impl<OnMention: FnMut(LocalId)> HirVisit for Mentions<OnMention> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            (self.on_mention)(id);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, target: &HirLValue) {
        if let Some(id) = target.as_local() {
            (self.on_mention)(id);
        }
        walk_hir_lvalue(self, target);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            (self.on_mention)(*id);
        }
    }
}

impl HirExpr {
    /// Every local this expression reads, rebinds or captures, anywhere inside it.
    pub fn locals_mentioned(&self) -> HashSet<LocalId> {
        let mut locals = HashSet::new();
        let mut walk = Mentions {
            on_mention: |id| {
                locals.insert(id);
            },
        };
        walk.visit_expr(self);
        locals
    }

    /// Whether `local` is among [`HirExpr::locals_mentioned`].
    pub fn mentions_local(&self, local: LocalId) -> bool {
        let mut found = false;
        let mut walk = Mentions {
            on_mention: |id| found |= id == local,
        };
        walk.visit_expr(self);
        found
    }

    /// `true` when this expression reads a local somewhere inside it.
    pub fn reads_a_local(&self) -> bool {
        self.any_expr(|expr| Probe::found_when(matches!(expr.kind, HirExprKind::Local(_))))
    }

    /// `true` when some local read inside this expression names storage, so the
    /// value may be, or hold, what a local of the frame already reaches.
    pub fn reads_a_local_naming_storage(&self) -> bool {
        self.any_expr(|expr| {
            let reads_one = matches!(expr.kind, HirExprKind::Local(_));
            Probe::found_when(reads_one && !expr.ty.is_primitive_or_void())
        })
    }
}

impl HirStmt {
    /// Every local this statement reads, rebinds or captures, anywhere inside it. A
    /// declaration names its own binding only through what its initialiser reads.
    pub fn locals_mentioned(&self) -> HashSet<LocalId> {
        let mut locals = HashSet::new();
        let mut walk = Mentions {
            on_mention: |id| {
                locals.insert(id);
            },
        };
        walk.visit_stmt(self);
        locals
    }

    /// Whether `local` is among [`HirStmt::locals_mentioned`].
    pub fn mentions_local(&self, local: LocalId) -> bool {
        let mut found = false;
        let mut walk = Mentions {
            on_mention: |id| found |= id == local,
        };
        walk.visit_stmt(self);
        found
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::{ArraySize, HirType};

    use crate::expr::{Capture, CaptureMode, EnvTier, HirAssignExpr, HirClosure, HirLValue};
    use crate::stmt::HirStmtKind;

    use super::*;

    /// The local a fixture reads.
    const READ: u32 = 1;
    /// The local a fixture rebinds.
    const WRITTEN: u32 = 2;

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn rebind(target: u32, value: HirExpr) -> HirExpr {
        ex(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(value),
        }))
    }

    /// A closure over the local a fixture reads.
    fn closure_over_the_read_local() -> HirExpr {
        ex(HirExprKind::Closure(HirClosure {
            fid: FunctionId::new(0),
            captures: vec![Capture {
                source: CaptureSource::Local(LocalId::new(READ)),
                ty: HirType::I32,
                mode: CaptureMode::ByValueCopy,
                refcount_on_capture: false,
                nullability: Default::default(),
            }],
            env_tier: EnvTier::Stack,
            escape: Default::default(),
        }))
    }

    #[test]
    fn test_a_captured_local_is_mentioned_and_is_not_a_read() {
        let closure = closure_over_the_read_local();
        let captured = LocalId::new(READ);
        assert_eq!(closure.locals_mentioned(), HashSet::from([captured]));
        assert!(closure.mentions_local(captured));
        assert!(!closure.contains_read_of(captured));
    }

    #[test]
    fn test_a_rebound_local_is_mentioned_and_is_not_a_read() {
        let store = rebind(WRITTEN, ex(HirExprKind::Local(LocalId::new(READ))));
        assert!(store.mentions_local(LocalId::new(WRITTEN)));
        assert!(!store.contains_read_of(LocalId::new(WRITTEN)));
        assert!(store.contains_read_of(LocalId::new(READ)));
    }

    /// The one-local question and the set answer alike, on every local a fixture
    /// names and on one it does not.
    #[test]
    fn test_mentions_local_agrees_with_locals_mentioned() {
        const UNNAMED: u32 = 3;
        let store = rebind(WRITTEN, closure_over_the_read_local());
        let stmt = HirStmt::new(HirStmtKind::Expression(store.clone()), Span::dummy());

        for local in [READ, WRITTEN, UNNAMED].map(LocalId::new) {
            let named = store.locals_mentioned().contains(&local);
            assert_eq!(store.mentions_local(local), named);
            assert_eq!(stmt.mentions_local(local), named);
        }
    }

    #[test]
    fn test_locals_mentioned_counts_a_rebind_target_and_a_read() {
        let store = rebind(WRITTEN, ex(HirExprKind::Local(LocalId::new(READ))));
        let named = store.locals_mentioned();
        assert!(
            named.contains(&LocalId::new(WRITTEN)),
            "the target is named"
        );
        assert!(named.contains(&LocalId::new(READ)), "the value is named");
    }

    #[test]
    fn test_locals_mentioned_of_a_literal_store_names_only_the_target() {
        let store = rebind(WRITTEN, ex(HirExprKind::IntLiteral(0)));
        let stmt = HirStmt::new(HirStmtKind::Expression(store), Span::dummy());
        assert_eq!(
            stmt.locals_mentioned(),
            HashSet::from([LocalId::new(WRITTEN)])
        );
    }

    #[test]
    fn test_locals_mentioned_of_a_literal_names_nothing() {
        assert!(ex(HirExprKind::IntLiteral(0)).locals_mentioned().is_empty());
    }

    #[test]
    fn test_reads_a_local_naming_storage_finds_an_array_inside_a_store() {
        let array = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(READ)),
        );
        assert!(rebind(WRITTEN, array).reads_a_local_naming_storage());
    }

    #[test]
    fn test_reads_a_local_naming_storage_ignores_a_number() {
        let number = ex(HirExprKind::Local(LocalId::new(READ)));
        assert!(!number.reads_a_local_naming_storage());
        assert!(!ex(HirExprKind::IntLiteral(0)).reads_a_local_naming_storage());
    }

    /// A target is written, not read.
    #[test]
    fn test_reads_a_local_naming_storage_ignores_the_target_of_a_store() {
        assert!(!rebind(WRITTEN, ex(HirExprKind::IntLiteral(0))).reads_a_local_naming_storage());
    }
}
