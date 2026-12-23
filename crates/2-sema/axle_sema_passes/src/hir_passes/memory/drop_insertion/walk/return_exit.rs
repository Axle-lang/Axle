//! The `return` exit: the cleanup chain a `return` flushes, and where the
//! returned value is computed relative to it.
//!
//! One question with one wrong answer that costs a use-after-free: the value
//! is evaluated after the chain unless something binds it first. The cases
//! below name exactly when it must be bound, and what stays alive across the
//! chain. Where a bound value goes, and how its raising sites are stamped, is
//! `walk::exit_value`, shared with the `throw`.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::carried_fields::StructPlace;
use super::exit_chain::ExitChain;
use super::exit_value::ValueOrder;
use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::elements::taken_element::TakenElement;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitEdge;
use crate::hir_passes::memory::drop_insertion::program::collectors::collect_locals;
use crate::hir_passes::memory::drop_insertion::PASS_NAME;

impl Walker<'_> {
    /// Flush the cleanup chain at a `return`. The returned value is
    /// evaluated *after* the scope-exit frees, so a binding it reads must
    /// either outlive the frees (it aliases the result) or be hoisted into
    /// a temp computed *before* them. Three cases, freeing as much as is
    /// provably safe.
    ///
    /// The block-tail mirror is `block_tail::hoist_result_past_decs`: same
    /// rules (`is_returnable_pod` ⇒ free every owning binding, since a
    /// scalar copy cannot alias freed storage; else keep the
    /// `ExitRetention::locals_kept_by` set alive), but applied to the single
    /// block frame rather than the whole scope stack — a `return` flushes
    /// every frame, a fall-through tail flushes only its own.
    pub(super) fn handle_return(
        &mut self,
        expr: Option<HirExpr>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let expr = expr.map(|value| self.take_returned_element(value, span, out));
        let expr = expr.map(|value| self.take_returned_field(value, span, out));
        match expr {
            // POD value reading through a local while owning bindings are live:
            // a scalar copy cannot alias freed storage, so hoist it, free every
            // owning binding, return the temp. Also for a read through a local
            // that may borrow-alias one (`let p = b.get(); return p.x;`) — a
            // relation this pass does not track.
            Some(e)
                if e.ty.is_value_primitive()
                    && self.has_owning_binding_in_scope()
                    && !collect_locals(&e).is_empty() =>
            {
                let chain = self.return_chain(&HashSet::new());
                self.return_value(e, ValueOrder::BeforeChain, chain, span, out);
            }
            Some(e) => {
                // Locals that may alias the value (everything except a
                // scratch passed borrowed into the returned call, which
                // E0513 forbids the callee from handing back).
                let escaping = self.kept_at_return(&e);
                match self.reads_freeable_owning_binding(&e, &escaping) {
                    // A freeable scratch hides in the value: hoist the value,
                    // free every owning binding except the ones it aliases.
                    true => {
                        let chain = self.return_chain(&escaping);
                        self.return_value(e, ValueOrder::BeforeChain, chain, span, out);
                    }
                    // Every read may alias the result, so every read is
                    // spared; the chain decides whether the value runs first.
                    false => {
                        let chain = self.return_chain(&self.read_at_exit(&e));
                        let order = chain.value_order(self.value_reach(&e));
                        self.return_value(e, order, chain, span, out);
                    }
                }
            }
            None => {
                let chain = self.return_chain(&HashSet::new());
                self.leave(chain, HirStmtKind::Return(None), span, out);
            }
        }
    }

    /// What a `return` runs: every open frame, sparing the bindings of `spared`.
    pub(super) fn return_chain(&self, spared: &HashSet<LocalId>) -> ExitChain {
        ExitChain::sparing(self.exits.leaving_body(), spared, ExitEdge::Normal)
    }

    fn return_value(
        &mut self,
        value: HirExpr,
        order: ValueOrder,
        chain: ExitChain,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let returning = |carried| HirStmtKind::Return(Some(carried));
        self.leave_with(value, order, chain, returning, span, out);
    }

    /// `return arr[i]` out of an array whose teardown walks its slots: bind
    /// the object to a temp and empty its slot, so the walk the return chain
    /// runs releases every sibling and the caller receives the object alone.
    /// The element proof clears exactly this return (`elements::taken_element`),
    /// so a walked array never reaches the chain with the object still in it.
    fn take_returned_element(
        &mut self,
        value: HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> HirExpr {
        let walked = TakenElement::of(&value)
            .and_then(|taken| taken.array_local())
            .is_some_and(|array| self.sole_object_owners.contains(&array));
        if !walked {
            return value;
        }
        let Some(empty_slot) = self.clear_freed_slot(&value, span) else {
            return value;
        };
        let ty = value.ty.clone();
        let taken = self.snapshot_into_temp(value, span, out);
        out.push(empty_slot);
        self.build_expr(span, ty, HirExprKind::Local(taken))
    }

    /// `return b.leaf`, or `return t` after `let t = b.leaf;`, out of an object
    /// the body releases whole: bind the object to a temp and empty the field,
    /// so the holder's destructor skips it and the caller receives the object
    /// alone. `returns_fresh` reads the same answer (`fields::taken_field`) to
    /// make the caller its owner, so the field is emptied whenever it says so.
    fn take_returned_field(
        &mut self,
        value: HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> HirExpr {
        let Some(field) = self.taken_fields.taken_by(&value) else {
            return value;
        };
        let Some(holder_ty) = self.local_tys.get(&field.holder).cloned() else {
            self.errors.push(SemanticError::lowering_invariant_broken(
                PASS_NAME,
                "the holder of a field a return takes out has no type",
                span,
            ));
            return value;
        };
        let holder = StructPlace {
            local: field.holder,
            ty: holder_ty,
            class: field.origin,
        };
        let ty = value.ty.clone();
        let taken = self.snapshot_into_temp(value, span, out);
        let emptied = self.empty_field(&holder, field.index, ty.clone(), span);
        out.push(emptied);
        self.build_expr(span, ty, HirExprKind::Local(taken))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExprKind};
    use axle_hir::stmt::HirVariableDecl;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
    use crate::hir_passes::memory::drop_insertion::test_support::{empty_finally, Fixture};
    use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

    /// The owned binding live at the `return`.
    const OWNED: LocalId = LocalId::new(5);
    /// The returned call, which may raise.
    const CALL: HirNodeId = HirNodeId::new(7);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `g()`, an `i32` call reading no local.
    fn raising_call() -> HirExpr {
        HirExpr::new(
            CALL,
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// What the walk made of one `return g();`.
    struct Rewritten {
        /// The statements the `return` became.
        out: Vec<HirStmt>,
        /// The locals the call's unwind edge releases.
        replayed: Vec<LocalId>,
        /// The locals owed only once the raise leaves the `try` that received it.
        withheld: Vec<LocalId>,
    }

    /// What surrounds the `return`.
    #[derive(Clone, Copy)]
    enum Around {
        /// Nothing is registered.
        Nothing,
        /// `OWNED` is live in the one open scope.
        Owner,
        /// `OWNED` is live below a `try` the `return` sits in, which receives
        /// whatever the call raises.
        OwnerUnderReceivingTry,
        /// A `defer` is pending in the one open scope.
        PendingDefer,
    }

    /// `return g();` walked with `around` in place.
    fn rewrite_return(around: Around) -> Rewritten {
        let mut fx = Fixture::new();
        let mut out = Vec::new();
        {
            let mut w = fx.walker();
            w.exits.open().expect("a serial is available");
            w.local_tys
                .insert(OWNED, HirType::HeapShared(Box::new(HirType::I32)));
            match around {
                Around::Nothing => {}
                Around::Owner => w.register_cleanup(OWNED),
                Around::OwnerUnderReceivingTry => {
                    w.register_cleanup(OWNED);
                    w.exits
                        .enter_handler(TryFrame::open(&[], Some(&empty_finally())));
                    w.exits.open().expect("a serial is available");
                }
                Around::PendingDefer => {
                    let body = HirStmt::new(
                        HirStmtKind::Expression(HirExpr::new(
                            HirNodeId::new(40),
                            sp(),
                            HirType::Unit,
                            HirExprKind::IntLiteral(0),
                        )),
                        sp(),
                    );
                    w.exits
                        .register(CleanupEntry::Defer(Box::new(body)))
                        .expect("a frame is open");
                }
            }
            w.handle_return(Some(raising_call()), sp(), &mut out);
        }
        let stamp = fx.unwind_stamps.get(&CALL);
        let replayed = stamp
            .map(|stamp| stamp.stmts.iter().filter_map(released_local).collect())
            .unwrap_or_default();
        let withheld = stamp
            .map(|stamp| {
                stamp
                    .withheld
                    .iter()
                    .flat_map(|level| level.stmts.iter().filter_map(released_local))
                    .collect()
            })
            .unwrap_or_default();
        Rewritten {
            out,
            replayed,
            withheld,
        }
    }

    fn released_local(stmt: &HirStmt) -> Option<LocalId> {
        match &stmt.kind {
            HirStmtKind::Expression(e) => match &e.kind {
                HirExprKind::RefcountDec { inner, .. } => match inner.kind {
                    HirExprKind::Local(local) => Some(local),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }

    fn evaluates_the_call_into_a_temp(stmt: &HirStmt) -> bool {
        matches!(&stmt.kind,
            HirStmtKind::VariableDecl(HirVariableDecl { init: Some(init), .. }) if init.id == CALL)
    }

    fn is_the_call_returned_in_place(out: &[HirStmt]) -> bool {
        matches!(out.last().map(|s| &s.kind),
            Some(HirStmtKind::Return(Some(value))) if value.id == CALL)
    }

    /// The raise leaves the frame, so nothing reads what the chain releases:
    /// the release runs first, the call stays in the `return` (and stays a tail
    /// call), and the edge replays nothing the chain already released.
    #[test]
    fn test_handle_return_raising_value_leaving_the_frame_stays_in_place_and_replays_nothing() {
        let Rewritten { out, replayed, .. } = rewrite_return(Around::Owner);
        assert!(
            replayed.is_empty(),
            "the chain released the binding, so the edge must not release it again"
        );
        assert!(is_the_call_returned_in_place(&out), "got {out:?}");
        assert!(
            out.iter().any(|s| released_local(s) == Some(OWNED)),
            "the release runs ahead of the return, got {out:?}"
        );
        assert!(
            !out.iter().any(evaluates_the_call_into_a_temp),
            "got {out:?}"
        );
    }

    /// A `try` of the frame receives the raise and its handler reads the
    /// binding: the call runs first and its edge replays the binding.
    #[test]
    fn test_handle_return_raising_value_into_a_receiving_try_runs_before_the_release() {
        let Rewritten {
            out,
            replayed,
            withheld,
        } = rewrite_return(Around::OwnerUnderReceivingTry);
        assert!(
            replayed.is_empty(),
            "the handler's floor is above the binding"
        );
        assert_eq!(
            withheld,
            vec![OWNED],
            "the binding is owed once the raise leaves the try, so it must still be live"
        );
        let [value, HirStmt {
            kind: HirStmtKind::LeaveTry(outside),
            ..
        }] = out.as_slice()
        else {
            panic!("the value, then the exit outside the try, got {out:?}");
        };
        assert!(evaluates_the_call_into_a_temp(value), "got {out:?}");
        assert!(
            outside
                .stmts
                .iter()
                .any(|s| released_local(s) == Some(OWNED)),
            "the binding declared around the try is released outside it, got {out:?}"
        );
        assert!(!is_the_call_returned_in_place(&out), "got {out:?}");
    }

    /// A pending `defer` is user code in the chain: the value runs before it
    /// even though nothing receives the raise.
    #[test]
    fn test_handle_return_raising_value_with_a_pending_defer_runs_first() {
        let Rewritten { out, .. } = rewrite_return(Around::PendingDefer);
        assert!(!is_the_call_returned_in_place(&out), "got {out:?}");
        assert!(
            out.iter().any(evaluates_the_call_into_a_temp),
            "got {out:?}"
        );
    }

    /// With nothing to release, the call stays in the terminator: no temp is
    /// paid where no release could run ahead of it.
    #[test]
    fn test_handle_return_raising_value_without_release_stays_in_the_terminator() {
        let Rewritten { out, replayed, .. } = rewrite_return(Around::Nothing);
        assert!(replayed.is_empty());
        assert!(
            is_the_call_returned_in_place(&out) && out.len() == 1,
            "a return with no release keeps its call in place, got {out:?}"
        );
    }
}
