//! The `throw` exit: the releases a `throw` runs ahead of itself, the ones it
//! withholds for the handlers of its frame, and where the thrown value is
//! computed relative to them.
//!
//! The mirror of `walk::return_exit`, with two differences. The chain stops at
//! the floor of the `try` that receives the thrown class, and every local the
//! thrown value reads is spared, with no scratch-freeable split: the value
//! leaves the frame with the exception, so a read cannot be proven not to
//! alias it, and keeping it alive leaks on the exception path but never
//! dangles. Where the value goes is `walk::exit_value`, shared with `return`.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{HirStmt, HirStmtKind, HirThrowStmt};

use super::exit_chain::ExitChain;
use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::program::collectors::collect_locals;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::Raised;

/// What one `throw` owes, split by who runs it.
struct ThrowExit {
    /// What the `throw` runs ahead of itself: the frames down to the floor of
    /// the `try` that receives it.
    chain: ExitChain,
    /// What sits below that floor, one list per enclosing `try`, innermost
    /// first: kept for the handlers and `finally` bodies of this frame.
    withheld: Vec<Vec<CleanupEntry>>,
}

impl Walker<'_> {
    /// Rewrite one `throw`: its releases, its withheld levels, and its value
    /// placed against them.
    pub(super) fn handle_throw(
        &mut self,
        mut throw: HirThrowStmt,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        // Asked of the value as the source wrote it, before the chain runs:
        // the chain is what hands the value on, and the question is who owned
        // it up to here. A temp the value is bound to below is no owner.
        throw.value_owned = self.thrown_value_is_owned_here(&throw.value);
        let referenced = collect_locals(&throw.value);
        // The class this `throw` names decides which enclosing `try`
        // receives it, and therefore how far down the releases reach.
        let raised = Raised::from_thrown_class(throw.thrown_class);
        let ThrowExit { chain, withheld } = self.throw_exit(&referenced, &raised);
        let order = chain.value_order(self.value_reach(&throw.value));
        let value = throw.value.clone();
        // What sits below the floor is owed only once the exception has left
        // every handler and `finally` of this frame behind.
        throw.set_withheld(self.withheld_throw_decs(withheld, &referenced, span));
        let throwing = |thrown| {
            HirStmtKind::Throw(HirThrowStmt {
                value: thrown,
                ..throw
            })
        };
        self.leave_with(value, order, chain, throwing, span, out);
    }

    /// What a `throw` raising `raised` owes, sparing the bindings of `skip`.
    ///
    /// An exception a `try` in this frame receives is handled here, so the
    /// chain releases only the bindings that body registered: the handler reads
    /// the rest. One no `try` receives leaves the function, and its chain
    /// releases every binding.
    fn throw_exit(&self, skip: &HashSet<LocalId>, raised: &Raised) -> ThrowExit {
        let raise = self.raise_of(raised);
        ThrowExit {
            chain: ExitChain::raising(raise.released, skip),
            withheld: raise.withheld,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{
        CallEffect, HirAllocation, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
    };
    use axle_hir::stmt::HirVariableDecl;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::{empty_finally, Fixture};
    use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

    /// The owned binding live at the `throw`.
    const OWNED: LocalId = LocalId::new(5);
    /// The call the thrown value is built by, which may raise.
    const CALL: HirNodeId = HirNodeId::new(7);
    /// The allocation the thrown value is built by, whose constructor may raise.
    const ALLOCATION: HirNodeId = HirNodeId::new(8);
    /// The class the thrown value is an instance of.
    const THROWN: TypeId = TypeId::new(1);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `throw mk();` — a call reading no local builds the exception.
    fn throw_of_a_call() -> HirThrowStmt {
        HirThrowStmt {
            value: HirExpr::new(
                CALL,
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(THROWN))),
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(0)),
                    args: vec![],
                    callee_span: sp(),
                    effect: CallEffect::default(),
                }),
            ),
            thrown_class: None,
            value_owned: false,
            withheld: Vec::new(),
        }
    }

    /// Where `OWNED` is registered when the `throw` is reached.
    #[derive(Clone, Copy)]
    enum Owner {
        /// Nothing is registered.
        Absent,
        /// In the one open scope, which no `try` encloses.
        InScope,
        /// In a scope opened before a `try` whose body holds the `throw`.
        BeforeTheTry,
        /// In the body of a `try` that receives the `throw`.
        InsideTheTry,
    }

    /// What the walk made of one `throw mk();`.
    struct Rewritten {
        /// The statements the `throw` became.
        out: Vec<HirStmt>,
        /// The locals the call's unwind edge releases.
        replayed: Vec<LocalId>,
    }

    /// `throw mk();` walked with `OWNED` registered where `owner` says.
    fn rewrite_throw(owner: Owner) -> Rewritten {
        let mut fx = Fixture::new();
        let mut out = Vec::new();
        {
            let mut w = fx.walker();
            w.local_tys
                .insert(OWNED, HirType::HeapShared(Box::new(HirType::I32)));
            w.exits.open().expect("a serial is available");
            match owner {
                Owner::Absent => {}
                Owner::InScope => w.register_cleanup(OWNED),
                Owner::BeforeTheTry => {
                    w.register_cleanup(OWNED);
                    w.exits
                        .enter_handler(TryFrame::open(&[], Some(&empty_finally())));
                    w.exits.open().expect("a serial is available");
                }
                Owner::InsideTheTry => {
                    w.exits
                        .enter_handler(TryFrame::open(&[], Some(&empty_finally())));
                    w.exits.open().expect("a serial is available");
                    w.register_cleanup(OWNED);
                }
            }
            w.handle_throw(throw_of_a_call(), sp(), &mut out);
        }
        let replayed = fx
            .unwind_stamps
            .get(&CALL)
            .map(|stamp| stamp.stmts.iter().filter_map(released_local).collect())
            .unwrap_or_default();
        Rewritten { out, replayed }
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

    fn evaluates_the_call(stmt: &HirStmt) -> bool {
        match &stmt.kind {
            HirStmtKind::VariableDecl(HirVariableDecl {
                init: Some(init), ..
            }) => init.id == CALL,
            HirStmtKind::Throw(throw) => throw.value.id == CALL,
            _ => false,
        }
    }

    /// The `throw` the statement list ends in.
    fn thrown(out: &[HirStmt]) -> Option<&HirThrowStmt> {
        match out.last().map(|s| &s.kind) {
            Some(HirStmtKind::Throw(throw)) => Some(throw),
            _ => None,
        }
    }

    /// The statement list is one `throw` of the call itself.
    fn is_the_call_thrown_in_place(out: &[HirStmt]) -> bool {
        out.len() == 1 && thrown(out).is_some_and(|throw| throw.value.id == CALL)
    }

    /// No `try` of the frame receives the raise: the edge leaves the function,
    /// so the call stays in the `throw`, the chain runs ahead of it, and the
    /// edge replays nothing the chain already released.
    #[test]
    fn test_handle_throw_raising_value_leaving_the_frame_stays_in_place_and_replays_nothing() {
        let Rewritten { out, replayed } = rewrite_throw(Owner::InScope);
        assert!(
            replayed.is_empty(),
            "the chain released the binding, so the edge must not release it again"
        );
        let call_at = out.iter().position(evaluates_the_call);
        let release_at = out.iter().position(|s| released_local(s) == Some(OWNED));
        assert!(
            matches!((call_at, release_at), (Some(call), Some(release)) if release < call),
            "the release runs ahead of the throw, got {out:?}"
        );
        assert!(
            thrown(&out).is_some_and(|throw| throw.value.id == CALL),
            "the throw keeps its call, got {out:?}"
        );
    }

    /// A `try` of the frame receives the raise, and its handler reads what the
    /// chain releases: the call runs first, and its edge replays the binding.
    #[test]
    fn test_handle_throw_raising_value_into_a_receiving_try_runs_before_the_release() {
        let Rewritten { out, replayed } = rewrite_throw(Owner::InsideTheTry);
        assert_eq!(replayed, vec![OWNED], "the edge replays the live binding");
        let call_at = out.iter().position(evaluates_the_call);
        let release_at = out.iter().position(|s| released_local(s) == Some(OWNED));
        assert!(
            matches!((call_at, release_at), (Some(call), Some(release)) if call < release),
            "the call must be evaluated before the binding is released, got {out:?}"
        );
        assert!(
            thrown(&out).is_some_and(|throw| matches!(throw.value.kind, HirExprKind::Local(_))),
            "the throw raises the temp the call was bound to, got {out:?}"
        );
    }

    /// `throw new X();` — the frame allocated the exception, so it owns it.
    fn throw_of_an_allocation() -> HirThrowStmt {
        HirThrowStmt {
            value: HirExpr::new(
                ALLOCATION,
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(THROWN))),
                HirExprKind::HeapAlloc(HirAllocation {
                    escape: Default::default(),
                    ctor: Default::default(),
                    ctor_fid: None,
                    ty: THROWN,
                    args: vec![],
                    strategy: HirAllocStrategy::default(),
                    unwind: Default::default(),
                }),
            ),
            ..throw_of_a_call()
        }
    }

    /// A constructor may raise, so the allocation is bound ahead of the
    /// release; its ownership is still the allocation's. Asked of the temp it
    /// was bound to, which holds no release, it would read `false`, and a
    /// stdlib exception thrown this way would never be released.
    #[test]
    fn test_handle_throw_hoisted_allocation_keeps_its_ownership() {
        let mut fx = Fixture::new();
        let mut out = Vec::new();
        {
            let mut w = fx.walker();
            w.local_tys
                .insert(OWNED, HirType::HeapShared(Box::new(HirType::I32)));
            w.exits
                .enter_handler(TryFrame::open(&[], Some(&empty_finally())));
            w.exits.open().expect("a serial is available");
            w.register_cleanup(OWNED);
            w.handle_throw(throw_of_an_allocation(), sp(), &mut out);
        }
        assert!(
            matches!(out.first().map(|s| &s.kind),
                Some(HirStmtKind::VariableDecl(HirVariableDecl { init: Some(init), .. }))
                    if init.id == ALLOCATION),
            "the allocation runs before the release, got {out:?}"
        );
        assert!(
            thrown(&out).is_some_and(|throw| throw.value_owned),
            "the thrown allocation stays the frame's to release, got {out:?}"
        );
    }

    /// With nothing to release, the call stays in the `throw`: no temp is paid
    /// where no release could run ahead of it.
    #[test]
    fn test_handle_throw_raising_value_without_release_stays_in_the_throw() {
        let Rewritten { out, replayed } = rewrite_throw(Owner::Absent);
        assert!(replayed.is_empty());
        assert!(
            is_the_call_thrown_in_place(&out),
            "a throw with no release keeps its call in place, got {out:?}"
        );
    }

    /// A binding below the floor of the `try` that receives the throw is
    /// withheld, not released ahead of it, so the chain runs nothing and the
    /// call keeps its place even though an owner is in scope.
    #[test]
    fn test_handle_throw_owner_below_the_receiving_try_leaves_the_call_in_place() {
        let Rewritten { out, replayed } = rewrite_throw(Owner::BeforeTheTry);
        assert!(replayed.is_empty(), "the try's handler still reads it");
        assert!(
            is_the_call_thrown_in_place(&out),
            "nothing runs ahead of this throw, got {out:?}"
        );
        assert!(
            thrown(&out).is_some_and(|throw| !throw.withheld.is_empty()),
            "the binding is owed once the exception leaves the try"
        );
    }
}
