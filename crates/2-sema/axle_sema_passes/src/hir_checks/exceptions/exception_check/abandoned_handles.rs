//! A launch whose handle dies unconsumed loses the exception its callee declares
//! (**E0005**).
//!
//! The runtime abandons such a task: it runs to its end and the exception it
//! raised is discarded. Nobody receives it, so neither a `catch` nor the
//! function's own `!` set can cover it, and the charge is unconditional. A
//! callee that declares no exception charges nothing, which keeps a background
//! task that cannot throw free of ceremony.
//!
//! Two shapes are read: a launch discarded on the spot (`spawn f();`), and a
//! local some path out of the function reaches without reading it. The second
//! is the question E0769 already asks, with the same polarity, so the two
//! agree on which handles are lost.
//!
//! Entry: one user function after drop insertion. Exit: one E0005 per lost
//! exception of each launch that minted the handle. Read-only.

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;

use crate::hir_checks::concurrency::handle_origins::{carries_handle, CalleeResolver};

use super::{ChargeSite, ExceptionVisitor};

impl ExceptionVisitor<'_> {
    /// Charge the launches behind `expr` when its value is discarded.
    ///
    /// Only a launch is read: a `spawn`, or a call to an `async fn`. A plain
    /// function returning a `Future` is charged at its own call already, under
    /// the same set, and any other expression hands no fresh handle to nobody.
    pub(super) fn charge_discarded(&mut self, expr: &HirExpr) {
        let is_launch = match &expr.kind {
            HirExprKind::Spawn(_) => true,
            HirExprKind::Call(call) => self
                .callee_fid(&call.target)
                .is_some_and(|fid| self.is_async_fn(fid)),
            _ => false,
        };
        if !is_launch || !carries_handle(&expr.ty) {
            return;
        }
        let callees = CalleeResolver {
            program: self.program,
            indices: self.indices,
        };
        for fid in self.origins.minters(&callees, expr) {
            self.check_callee_throws(fid, expr.span, ChargeSite::Abandoned);
        }
    }

    /// Charge the launches behind each handle local of `f` that some path out
    /// of the function reaches without reading it.
    pub(super) fn charge_unread(&mut self, f: &HirFunction) {
        let callees = CalleeResolver {
            program: self.program,
            indices: self.indices,
        };
        let origins = self.origins;
        for handle in origins.unread_at_exit(&callees, f) {
            let mut minters: Vec<FunctionId> = origins.of_local(handle).collect();
            minters.sort_by_key(|fid| fid.0);
            let span = f
                .locals
                .iter()
                .find(|local| local.id == handle)
                .map_or(f.span, |local| local.span);
            for fid in minters {
                self.check_callee_throws(fid, span, ChargeSite::Abandoned);
            }
        }
    }
}
