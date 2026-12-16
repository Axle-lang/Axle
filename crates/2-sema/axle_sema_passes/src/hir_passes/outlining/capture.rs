//! How a moved run's captures cross the call: the parameter each becomes, the
//! argument the caller passes for it, the call itself, and the rewrite that
//! reads every capture as its parameter inside the new body.
//!
//! The rules, one place for every pass that moves code out:
//!
//! | Capture | Parameter | Argument |
//! |---|---|---|
//! | the receiver | the caller's receiver parameter, as declared | that parameter |
//! | a caller parameter | the parameter, lent: an owned one is admitted only when it owns nothing | that parameter |
//! | a caller local the run only reads | a borrowed parameter of its type | the local |
//! | a caller local the run writes through (a `T[]`) | a `mut` parameter | the local |
//!
//! Entry: a caller and the captures its admission rule let through. Exit:
//! parameters with no id yet, and the call; nothing in the caller changes.

use std::collections::HashMap;

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirParameter, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use super::scan::Capture;

/// A capture, and whether the run writes through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes) struct Captured {
    pub(in crate::hir_passes) capture: Capture,
    pub(in crate::hir_passes) written: Written,
}

/// Whether a run writes through a capture it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_passes) enum Written {
    Yes,
    No,
}

impl From<bool> for Written {
    fn from(written: bool) -> Self {
        match written {
            true => Written::Yes,
            false => Written::No,
        }
    }
}

/// What one capture becomes: the new function's parameter (its id still to
/// be assigned) and the caller-side expression the call passes for it.
pub(in crate::hir_passes) struct Bound {
    pub(in crate::hir_passes) param: HirParameter,
    pub(in crate::hir_passes) arg: HirExprKind,
}

impl Captured {
    /// The parameter and argument the module doc's table gives, or `None` when
    /// the caller does not hold what the run reads: the move is then not made,
    /// rather than made with a parameter of the wrong type.
    ///
    /// A written capture of any type becomes a `mut` parameter here; that the
    /// written capture is a `T[]` is the consumer's admission rule, not this
    /// table's.
    pub(in crate::hir_passes) fn bind(self, caller: &HirFunction) -> Option<Bound> {
        let param_named = |p: ParamId| caller.params.iter().find(|q| q.id == p).cloned();

        match self.capture {
            Capture::SelfValue => {
                let receiver = caller.receiver_param()?;
                Some(Bound {
                    param: param_named(receiver)?,
                    arg: HirExprKind::Param(receiver),
                })
            }
            Capture::Param(p) => {
                let param = param_named(p)?;
                let ownership = match param.ownership {
                    OwnershipKind::Owned => OwnershipKind::Borrowed,
                    kept => kept,
                };

                Some(Bound {
                    param: HirParameter {
                        name: param.name,
                        ty: param.ty,
                        ownership,
                        span: param.span,
                        ..Default::default()
                    },
                    arg: HirExprKind::Param(p),
                })
            }
            Capture::Local(l) => {
                let local = caller.local(l)?;
                let ownership = match self.written {
                    Written::Yes => OwnershipKind::Mutable,
                    Written::No => OwnershipKind::Borrowed,
                };

                Some(Bound {
                    param: HirParameter {
                        name: local.name.clone(),
                        ty: local.ty.clone(),
                        ownership,
                        span: local.span,
                        ..Default::default()
                    },
                    arg: HirExprKind::Local(l),
                })
            }
        }
    }
}

/// The call to the function a run moved into, answering `returns`.
pub(in crate::hir_passes) fn call(
    callee: FunctionId,
    args: Vec<HirExpr>,
    returns: HirType,
    span: Span,
    ids: &mut NodeIdAllocator,
) -> HirExpr {
    HirExpr::new(
        ids.fresh(),
        span,
        returns,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(callee),
            args,
            callee_span: span,
            effect: Default::default(),
        }),
    )
}

/// Every capture read as the parameter it became.
pub(in crate::hir_passes) struct CaptureMap {
    /// The caller's receiver parameter, which a region reads as
    /// [`Capture::SelfValue`] however it is spelled.
    receiver: Option<ParamId>,
    params: HashMap<Capture, ParamId>,
}

impl CaptureMap {
    /// A map for a region of a function whose receiver parameter is
    /// `receiver`, each capture to the parameter it became.
    pub(in crate::hir_passes) fn new(
        receiver: Option<ParamId>,
        params: HashMap<Capture, ParamId>,
    ) -> Self {
        Self { receiver, params }
    }

    /// The parameter a read of a capture became; `None` for every other node.
    fn param_of(&self, kind: &HirExprKind) -> Option<ParamId> {
        let capture = if let HirExprKind::Param(p) = kind {
            if Some(*p) == self.receiver {
                Capture::SelfValue
            } else {
                Capture::Param(*p)
            }
        } else if let HirExprKind::Local(l) = kind {
            Capture::Local(*l)
        } else if matches!(kind, HirExprKind::SelfExpr) {
            Capture::SelfValue
        } else {
            return None;
        };

        self.params.get(&capture).copied()
    }
}

impl HirVisitMut for CaptureMap {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(param) = self.param_of(&expr.kind) {
            expr.kind = HirExprKind::Param(param);
            return;
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Param(p) = lvalue {
            if let Some(param) = self.params.get(&Capture::Param(*p)) {
                *p = *param;
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}
