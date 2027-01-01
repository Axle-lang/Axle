//! Where an exit's value is computed against the chain the exit runs.
//!
//! A `return` and a `throw` run a chain of releases and deferred bodies ahead
//! of their terminator, and the terminator evaluates the value it carries. Left
//! there, the value runs after the chain; bound into a temp first, it runs
//! before. [`ExitChain::value_order`] decides which, and [`Walker::leave_with`]
//! emits the decision and stamps the value's raising sites to match. Both exits
//! ask the same question of the same kind of chain, so the rule lives here once.
//!
//! Entry: a chain taken from the exit frames with the exit's spared bindings
//! already removed. Exit: the chain is emitted into the statement list, and the
//! expression handed back is the one the terminator carries.

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_ownership::provenance::{MadeShape, StorageProvenance, UnprovenStorage};

use super::exit_chain::ExitChain;
use super::walker::Walker;
use super::walker_ops::CallIdCollector;
use crate::hir_passes::memory::drop_insertion::bindings::flag_minting::FlagIntent;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;

/// Where an exit's value is evaluated relative to the chain the exit runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueOrder {
    /// Bound into a temp ahead of the chain; the terminator reads the temp.
    BeforeChain,
    /// Left in the terminator, so it is evaluated once the chain has run.
    InTerminator,
}

/// Where a raise from the value of an exit goes, from the least to the most
/// constraining on the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ValueReach {
    /// The value is a literal: it reads nothing the chain could change.
    Constant,
    /// The value raises nowhere.
    Quiet,
    /// A raise leaves the frame: nothing of this frame reads what it owns.
    LeavesFrame,
    /// A raise may be received by a `try` or `finally` of this frame, whose
    /// clauses read the bindings the chain would have released.
    IntoHandler,
}

/// The release a value on its way out owes if user code of the exit raises or
/// leaves by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwedIfAbandoned {
    /// None, or none that is known to be this value's alone.
    Nothing,
    /// The object or buffer the value made, freed whole. A declaration would
    /// leave it out: its allocation is stamped as leaving the frame, which it
    /// does on the path that completes.
    ByType,
    /// What a `let` of the same initialiser would release.
    AsDeclared,
}

impl ExitChain {
    /// Whether `value` may stay in the terminator, after this chain.
    ///
    /// A chain that runs nothing leaves the value where it is, so no temp is
    /// paid where nothing could run ahead of it. Otherwise two things force the
    /// value first:
    ///
    /// - a deferred body or a `finally` is user code in the chain, so
    ///   `return x` would report what it wrote, where a literal cannot;
    /// - a raise from the value that a handler of this frame receives reads the
    ///   bindings the chain released, so the handler must see them alive.
    ///
    /// A raise that leaves the frame forces nothing: its edge is stamped past
    /// the chain ([`Walker::stamp_throwing_calls_past`]), so the value stays in
    /// the terminator, a `return f(x)` stays a tail call, and the releases are
    /// not held up behind the call.
    #[must_use]
    pub(super) fn value_order(&self, reach: ValueReach) -> ValueOrder {
        let forced = match reach {
            ValueReach::Constant => false,
            ValueReach::Quiet | ValueReach::LeavesFrame => self.runs_user_code(),
            ValueReach::IntoHandler => !self.is_empty(),
        };
        match forced {
            true => ValueOrder::BeforeChain,
            false => ValueOrder::InTerminator,
        }
    }
}

impl Walker<'_> {
    /// Where a raise from a site of `value` goes, read from the frames as they
    /// stand ahead of the chain.
    pub(super) fn value_reach(&self, value: &HirExpr) -> ValueReach {
        if value.as_literal().is_some() {
            return ValueReach::Constant;
        }
        CallIdCollector::of(value)
            .ids
            .into_iter()
            .map(|(_, target)| {
                let raised = self.raised_at(target);
                match self.raise_of(&raised).withheld.is_empty() {
                    true => ValueReach::LeavesFrame,
                    false => ValueReach::IntoHandler,
                }
            })
            .max()
            .unwrap_or(ValueReach::Quiet)
    }

    /// Write the exit that carries `value`: `value` placed by `order`, `chain`,
    /// and the terminator `terminator` builds from the expression it carries,
    /// `value` itself or a read of the temp it was bound to ahead of the chain.
    ///
    /// A value bound first is stamped with everything still live, since the
    /// chain has not run. One left in the terminator is stamped past the chain,
    /// so its unwind edge replays only what the chain left owned.
    ///
    /// User code on the way out that raises, or leaves by itself, abandons the
    /// value: the temp owes its release there and at no other exit.
    ///
    /// The read keeps the value's span, so a diagnostic a later check reports
    /// on the terminator still points at the source expression.
    pub(super) fn leave_with(
        &mut self,
        value: HirExpr,
        order: ValueOrder,
        mut chain: ExitChain,
        terminator: impl FnOnce(HirExpr) -> HirStmtKind,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        match order {
            ValueOrder::BeforeChain => {
                let ty = value.ty.clone();
                let value_span = value.span;
                let tmp = self.bind_ahead_of(&chain, value, span, out);
                chain.carry(tmp);
                let carried = self.build_expr(value_span, ty, HirExprKind::Local(tmp));
                self.leave(chain, terminator(carried), span, out);
                self.drop_scope_entry(tmp);
            }
            ValueOrder::InTerminator => {
                self.stamp_throwing_calls_past(&value, span, &chain);
                self.leave(chain, terminator(value), span, out);
            }
        }
    }

    /// Bind `value` to a temp, and file what the temp owes if user code of
    /// `chain` abandons it.
    fn bind_ahead_of(
        &mut self,
        chain: &ExitChain,
        value: HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> LocalId {
        let owed = match chain.runs_user_code() {
            true => self.owed_if_abandoned(&value),
            false => OwedIfAbandoned::Nothing,
        };
        let decl = self.temp_holding(value, span);
        let tmp = decl.local;
        match owed {
            OwedIfAbandoned::AsDeclared => {
                self.handle_variable_decl(decl, span, FlagIntent::NoFlag, out);
            }
            OwedIfAbandoned::ByType | OwedIfAbandoned::Nothing => {
                if let Some(init) = &decl.init {
                    self.stamp_throwing_calls(init, span);
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            }
        }
        if owed == OwedIfAbandoned::ByType {
            self.file_release_acquired(tmp, ReleasePlan::ByType);
        }
        tmp
    }

    /// What is lost with `value` when the exit carrying it is abandoned.
    ///
    /// A value that may name storage a live binding releases answers
    /// [`OwedIfAbandoned::Nothing`]: that release runs on the same edge, and a
    /// second one would free the storage twice. So does a shape that is not
    /// known to be new; the cost is a leak on that edge.
    fn owed_if_abandoned(&self, value: &HirExpr) -> OwedIfAbandoned {
        let kept = self.kept_at_return(value);
        if self
            .exits
            .entries()
            .any(|entry| entry.releases_one_of(&kept))
        {
            return OwedIfAbandoned::Nothing;
        }
        if self.is_freed_whole(value) {
            return OwedIfAbandoned::ByType;
        }
        match self.callee_returns().provenance_of(value) {
            StorageProvenance::HandedOver
            | StorageProvenance::Made(MadeShape::Value)
            | StorageProvenance::Counted
            | StorageProvenance::Unproven(
                UnprovenStorage::CalleeMayAlias | UnprovenStorage::BorrowedPart,
            ) => OwedIfAbandoned::AsDeclared,
            StorageProvenance::Made(
                MadeShape::Object
                | MadeShape::Array
                | MadeShape::ChosenArray
                | MadeShape::Text
                | MadeShape::ChosenText,
            )
            | StorageProvenance::FrameResident
            | StorageProvenance::Static
            | StorageProvenance::Nothing
            | StorageProvenance::Unproven(
                UnprovenStorage::ExistingStorage
                | UnprovenStorage::ResultOfLaunch
                | UnprovenStorage::SomeBranchesBorrow
                | UnprovenStorage::MixedReleases,
            ) => OwedIfAbandoned::Nothing,
        }
    }

    /// Whether `value` is an object or a buffer the release its type names frees,
    /// and no constructor that built it may have kept it.
    fn is_freed_whole(&self, value: &HirExpr) -> bool {
        let has_a_release_by_type =
            self.owned_object_drop(&value.ty).is_some() || value.ty.is_dynamic_array();
        let facts = self.tables.exit_retention.facts;
        let kept_by_its_constructor = |leaf: &&HirExpr| facts.allocation_may_park_receiver(leaf);
        has_a_release_by_type
            && self.callee_returns().is_freed_by_its_name(value)
            && !value
                .value_leaves_through_casts()
                .iter()
                .any(kept_by_its_constructor)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget};

    use axle_sema_ownership::exits::Step;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};
    use crate::hir_passes::memory::drop_insertion::test_support::{empty_finally, Fixture};
    use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

    /// The binding a chain releases.
    const OWNED: LocalId = LocalId::new(4);
    /// A second binding, live beside `OWNED`.
    const OTHER: LocalId = LocalId::new(6);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn call() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(1),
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

    fn literal() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(3),
        )
    }

    fn deferred() -> CleanupEntry {
        CleanupEntry::Defer(Box::new(HirStmt::new(
            HirStmtKind::Expression(literal()),
            sp(),
        )))
    }

    fn releasing() -> ExitChain {
        ExitChain::sparing(
            vec![Step::Run(CleanupEntry::Release(OWNED))],
            &HashSet::new(),
            ExitEdge::Normal,
        )
    }

    /// A raise a handler of the frame receives reads what the chain releases,
    /// so the value runs first.
    #[test]
    fn test_value_order_raise_into_a_handler_before_a_release_runs_first() {
        assert_eq!(
            releasing().value_order(ValueReach::IntoHandler),
            ValueOrder::BeforeChain
        );
    }

    /// A raise that leaves the frame is stamped past the chain instead, so the
    /// value keeps its place.
    #[test]
    fn test_value_order_raise_leaving_the_frame_stays_in_the_terminator() {
        assert_eq!(
            releasing().value_order(ValueReach::LeavesFrame),
            ValueOrder::InTerminator
        );
    }

    #[test]
    fn test_value_order_quiet_value_before_a_release_stays_in_the_terminator() {
        assert_eq!(
            releasing().value_order(ValueReach::Quiet),
            ValueOrder::InTerminator
        );
    }

    /// With nothing to run, even a value a handler receives keeps its place:
    /// the temp would buy nothing.
    #[test]
    fn test_value_order_empty_chain_keeps_a_handled_value_in_the_terminator() {
        assert_eq!(
            ExitChain::default().value_order(ValueReach::IntoHandler),
            ValueOrder::InTerminator
        );
    }

    /// A spared binding is not part of the chain, so sparing the only release
    /// leaves nothing to run ahead of the value.
    #[test]
    fn test_value_order_spared_release_keeps_a_handled_value_in_the_terminator() {
        let spared: HashSet<LocalId> = [OWNED].into_iter().collect();
        let chain = ExitChain::sparing(
            vec![Step::Run(CleanupEntry::Release(OWNED))],
            &spared,
            ExitEdge::Normal,
        );
        assert_eq!(
            chain.value_order(ValueReach::IntoHandler),
            ValueOrder::InTerminator
        );
    }

    /// A literal reads the same after any user code, so it pays no temp.
    #[test]
    fn test_value_order_literal_stays_in_the_terminator_behind_a_deferred_body() {
        let chain = ExitChain::sparing(
            vec![Step::Run(deferred())],
            &HashSet::new(),
            ExitEdge::Normal,
        );
        assert_eq!(
            chain.value_order(ValueReach::Constant),
            ValueOrder::InTerminator
        );
    }

    /// A deferred body is user code in the chain, so even a quiet value is
    /// computed before it; sparing every binding does not remove it.
    #[test]
    fn test_value_order_deferred_body_forces_a_quiet_value_first() {
        let spared: HashSet<LocalId> = [OWNED].into_iter().collect();
        let chain = ExitChain::sparing(
            vec![
                Step::Run(deferred()),
                Step::Run(CleanupEntry::Release(OWNED)),
            ],
            &spared,
            ExitEdge::Normal,
        );
        assert_eq!(
            chain.value_order(ValueReach::Quiet),
            ValueOrder::BeforeChain
        );
    }

    /// The reach is ordered by how much it constrains the chain, which is what
    /// lets a value with several sites answer for the worst of them.
    #[test]
    fn test_value_reach_orders_from_quiet_to_a_handler() {
        assert!(ValueReach::Quiet < ValueReach::LeavesFrame);
        assert!(ValueReach::LeavesFrame < ValueReach::IntoHandler);
    }

    #[test]
    fn test_has_run_names_the_released_bindings_only() {
        let chain = releasing();
        assert!(chain.has_run(&CleanupEntry::Release(OWNED)));
        assert!(!chain.has_run(&CleanupEntry::Release(OTHER)));
        assert!(!chain.has_run(&deferred()));
    }

    #[test]
    fn test_value_reach_of_a_literal_is_constant() {
        let mut fx = Fixture::new();
        assert_eq!(fx.walker().value_reach(&literal()), ValueReach::Constant);
    }

    #[test]
    fn test_value_reach_of_a_call_with_no_try_leaves_the_frame() {
        let mut fx = Fixture::new();
        assert_eq!(fx.walker().value_reach(&call()), ValueReach::LeavesFrame);
    }

    #[test]
    fn test_value_reach_of_a_call_under_a_try_goes_into_the_handler() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.exits
            .enter_handler(TryFrame::open(&[], Some(&empty_finally())));
        assert_eq!(w.value_reach(&call()), ValueReach::IntoHandler);
    }

    /// The locals one call's unwind edge releases.
    fn replayed_at_call(fx: &Fixture) -> Vec<LocalId> {
        fx.unwind_stamps
            .get(&call().id)
            .map(|stamp| {
                stamp
                    .stmts
                    .iter()
                    .filter_map(|stmt| match &stmt.kind {
                        HirStmtKind::Expression(HirExpr {
                            kind: HirExprKind::RefcountDec { inner, .. },
                            ..
                        }) => match inner.kind {
                            HirExprKind::Local(local) => Some(local),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Both bindings live at the call; the chain has released `OWNED` alone.
    fn stamp_after_releasing_owned() -> Vec<LocalId> {
        let mut fx = Fixture::new();
        {
            let mut w = fx.walker();
            w.exits.open().expect("a serial is available");
            for local in [OWNED, OTHER] {
                w.local_tys
                    .insert(local, HirType::HeapShared(Box::new(HirType::I32)));
                w.register_cleanup(local);
            }
            let spared: HashSet<LocalId> = [OTHER].into_iter().collect();
            let chain = ExitChain::sparing(w.exits.leaving_body(), &spared, ExitEdge::Normal);
            w.stamp_throwing_calls_past(&call(), sp(), &chain);
        }
        replayed_at_call(&fx)
    }

    /// The edge of a value left behind a chain replays only what the chain did
    /// not release: replaying `OWNED` again is the double release.
    #[test]
    fn test_stamp_throwing_calls_past_replays_only_what_the_chain_left() {
        assert_eq!(stamp_after_releasing_owned(), vec![OTHER]);
    }

    /// Against the empty chain, the same two bindings are both replayed: the
    /// filter is what removed `OWNED`, not the setup.
    #[test]
    fn test_stamp_throwing_calls_replays_every_live_binding_when_no_chain_ran() {
        let mut fx = Fixture::new();
        {
            let mut w = fx.walker();
            w.exits.open().expect("a serial is available");
            for local in [OWNED, OTHER] {
                w.local_tys
                    .insert(local, HirType::HeapShared(Box::new(HirType::I32)));
                w.register_cleanup(local);
            }
            w.stamp_throwing_calls(&call(), sp());
        }
        let mut replayed = replayed_at_call(&fx);
        replayed.sort();
        assert_eq!(replayed, vec![OWNED, OTHER]);
    }
}
