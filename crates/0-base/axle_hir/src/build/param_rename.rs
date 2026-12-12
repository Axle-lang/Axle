//! Moving a body's parameters onto locals — the rename, once.
//!
//! A pass that gives a parameter a local of its own (an `own` parameter's entry
//! binding, a written `Shared<T>` parameter's copy, the loop a self tail call
//! becomes) must rewrite every name the body reaches the parameter by: a read,
//! a store, and a closure's capture. A name left behind reads the parameter's
//! slot, which holds the value the call passed in, while the local holds the
//! current one: a closure built after a store, or on a later turn of the loop,
//! would capture a stale value with no diagnostic.
//!
//! `self` is a parameter too. When the receiver is mapped, a `self` read and a
//! capture of `self` move with it.
//!
//! Entry: a body and the locals its parameters move onto, the bindings not yet
//! declared. Exit: no node of the body names a mapped parameter, so a binding's
//! own `Param` initialiser, spliced in afterwards, is the one reading of the
//! slot left.

use std::collections::HashMap;

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use crate::stmt::HirBlock;
use crate::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

/// The parameters a body's names move onto locals.
#[derive(Debug, Clone, Copy)]
pub struct ParamRename<'a> {
    /// The local each mapped parameter moves onto.
    pub onto: &'a HashMap<ParamId, LocalId>,
    /// The parameter `self` stands for, when `self` moves with it.
    pub receiver: Option<ParamId>,
}

impl ParamRename<'_> {
    /// Rename every read, store and capture of a mapped parameter in `body`.
    pub fn apply(self, body: &mut HirBlock) {
        if self.onto.is_empty() {
            return;
        }
        Renamer { rename: self }.visit_block(body);
    }

    /// The local `param` moves onto, if it is mapped.
    fn local_of(self, param: ParamId) -> Option<LocalId> {
        self.onto.get(&param).copied()
    }

    /// The local the receiver moves onto, if `self` moves.
    fn receiver_local(self) -> Option<LocalId> {
        self.receiver.and_then(|receiver| self.local_of(receiver))
    }
}

/// The walk under [`ParamRename::apply`].
struct Renamer<'a> {
    rename: ParamRename<'a>,
}

impl Renamer<'_> {
    /// The local a read of a parameter, or of `self`, moves onto.
    fn local_named_by(&self, kind: &HirExprKind) -> Option<LocalId> {
        if let HirExprKind::Param(param) = kind {
            return self.rename.local_of(*param);
        }
        if let HirExprKind::SelfExpr = kind {
            return self.rename.receiver_local();
        }
        None
    }
}

impl HirVisitMut for Renamer<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(local) = self.local_named_by(&expr.kind) {
            expr.kind = HirExprKind::Local(local);
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Param(param) = lvalue {
            if let Some(local) = self.rename.local_of(*param) {
                *lvalue = HirLValue::Local(local);
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }

    /// A closure captures the value the name holds when it is built, which
    /// only the local holds once the body has stored into it.
    fn visit_capture_source(&mut self, source: &mut CaptureSource) {
        let renamed = match source {
            CaptureSource::Param(param) => self.rename.local_of(*param),
            CaptureSource::SelfRecv => self.rename.receiver_local(),
            CaptureSource::Local(_) => None,
        };
        if let Some(local) = renamed {
            *source = CaptureSource::Local(local);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{Capture, CaptureMode, EnvTier, HirAssignExpr, HirClosure};
    use crate::stmt::{HirStmt, HirStmtKind};
    use crate::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};

    const PARAM: ParamId = ParamId::new(0);
    const RECEIVER: ParamId = ParamId::new(1);
    const PARAM_LOCAL: LocalId = LocalId::new(4);
    const RECEIVER_LOCAL: LocalId = LocalId::new(5);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn capture(source: CaptureSource) -> Capture {
        Capture {
            source,
            ty: HirType::I32,
            mode: CaptureMode::ByValueCopy,
            refcount_on_capture: false,
            nullability: Default::default(),
        }
    }

    /// `param = 0; self; () => { param, self }`.
    fn body() -> HirBlock {
        let store = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(PARAM),
            value: Box::new(expr(HirExprKind::IntLiteral(0))),
        }));
        let closure = expr(HirExprKind::Closure(HirClosure {
            fid: FunctionId::new(0),
            captures: vec![
                capture(CaptureSource::Param(PARAM)),
                capture(CaptureSource::SelfRecv),
            ],
            env_tier: EnvTier::Stack,
            escape: Default::default(),
        }));
        HirBlock::new(
            vec![
                statement(store),
                statement(expr(HirExprKind::SelfExpr)),
                statement(closure),
            ],
            Span::dummy(),
        )
    }

    /// Every name of a parameter or of `self` the body still holds.
    #[derive(Default)]
    struct Names {
        params: usize,
        receivers: usize,
    }

    impl HirVisit for Names {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Param(_) = expr.kind {
                self.params += 1;
            }
            if let HirExprKind::SelfExpr = expr.kind {
                self.receivers += 1;
            }
            walk_hir_expr(self, expr);
        }

        fn visit_lvalue(&mut self, lvalue: &HirLValue) {
            if let HirLValue::Param(_) = lvalue {
                self.params += 1;
            }
            walk_hir_lvalue(self, lvalue);
        }

        fn visit_capture_source(&mut self, source: &CaptureSource) {
            match source {
                CaptureSource::Param(_) => self.params += 1,
                CaptureSource::SelfRecv => self.receivers += 1,
                CaptureSource::Local(_) => {}
            }
        }
    }

    fn names_left(body: &HirBlock) -> Names {
        let mut names = Names::default();
        names.visit_block(body);
        names
    }

    #[test]
    fn test_param_rename_moves_a_store_a_read_and_a_capture_onto_the_locals() {
        let onto = HashMap::from([(PARAM, PARAM_LOCAL), (RECEIVER, RECEIVER_LOCAL)]);
        let mut renamed = body();
        ParamRename {
            onto: &onto,
            receiver: Some(RECEIVER),
        }
        .apply(&mut renamed);
        let left = names_left(&renamed);
        assert_eq!(left.params, 0, "no store or capture names the parameter");
        assert_eq!(left.receivers, 0, "no read or capture names `self`");
    }

    #[test]
    fn test_param_rename_leaves_self_when_the_receiver_does_not_move() {
        let onto = HashMap::from([(PARAM, PARAM_LOCAL)]);
        let mut renamed = body();
        ParamRename {
            onto: &onto,
            receiver: None,
        }
        .apply(&mut renamed);
        let left = names_left(&renamed);
        assert_eq!(left.params, 0);
        assert_eq!(left.receivers, 2, "the read of `self` and its capture stay");
    }
}
