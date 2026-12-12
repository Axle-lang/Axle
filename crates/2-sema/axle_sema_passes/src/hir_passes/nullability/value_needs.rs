//! What a value needs in order to be non-null.
//!
//! A value is non-null when every producer it may come from is: a branch needs
//! each arm, a cast its operand. So the question is a conjunction over
//! producers, and a value reduces to [`Needs`]: some locals and parameters, or
//! a refusal.
//!
//! The proof is then asked of that summary and never of the tree again
//! ([`super::body_reading`]).
//!
//! Not type-based: a call result, an unproven parameter or a projection may
//! carry a zeroed slot the body cannot see.
//!
//! Entry: an expression. Exit: [`Needs`], holding ids only.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::dataflow::conjunctive::Requirements;

/// Where a value may come from, as far as its nullability is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Producer {
    /// An allocation or a literal aggregate made at that expression.
    Fresh,
    Local(LocalId),
    Param(ParamId),
    /// Anything this body cannot vouch for.
    Unvouched,
}

/// Hand `leaf` every producer `value` may come from.
///
/// A fresh allocation, a local or parameter, a cast of one, or a branch whose
/// every arm is one of those; a block without a tail yields nothing a reader
/// could hold, so it is unvouched.
fn each_producer(value: &HirExpr, leaf: &mut dyn FnMut(Producer)) {
    match &value.kind {
        HirExprKind::Local(id) => leaf(Producer::Local(*id)),
        HirExprKind::Param(id) => leaf(Producer::Param(*id)),
        HirExprKind::Cast(c) => each_producer(&c.expr, leaf),
        HirExprKind::Ternary(t) => {
            each_producer(&t.then_expr, leaf);
            each_producer(&t.else_expr, leaf);
        }
        HirExprKind::Match(m) => m.arms.iter().for_each(|arm| each_producer(&arm.body, leaf)),
        HirExprKind::MatchType(m) => m.arms.iter().for_each(|arm| each_producer(&arm.body, leaf)),
        HirExprKind::Block(b) => match b.result.as_deref() {
            Some(tail) => each_producer(tail, leaf),
            None => leaf(Producer::Unvouched),
        },
        HirExprKind::NullCoalesce(nc) => {
            each_producer(&nc.lhs, leaf);
            each_producer(&nc.rhs, leaf);
        }
        HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::ShareOwned(_) => leaf(Producer::Fresh),
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::Call(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => leaf(Producer::Unvouched),
    }
}

/// What one or several values need, joined: all of it, or nothing can help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Needs {
    /// Some producer is unvouched: no proof of the others makes it non-null.
    Refuted,
    /// Non-null exactly when each of these is. Empty means unconditionally.
    AllOf {
        locals: Vec<LocalId>,
        params: Vec<ParamId>,
    },
}

impl Default for Needs {
    fn default() -> Self {
        Needs::AllOf {
            locals: Vec::new(),
            params: Vec::new(),
        }
    }
}

impl Needs {
    /// What `value` alone needs.
    pub(super) fn of(value: &HirExpr) -> Self {
        let mut needs = Needs::default();
        needs.and_value(value);
        needs
    }

    /// Join `value`: the binding may also hold it.
    pub(super) fn and_value(&mut self, value: &HirExpr) {
        each_producer(value, &mut |producer| match (producer, &mut *self) {
            (Producer::Fresh, _) | (_, Needs::Refuted) => {}
            (Producer::Unvouched, needs) => *needs = Needs::Refuted,
            (Producer::Local(id), Needs::AllOf { locals, .. }) => locals.push(id),
            (Producer::Param(id), Needs::AllOf { params, .. }) => params.push(id),
        });
    }

    /// `true` when exactly these proven bindings are enough.
    pub(super) fn met_by(&self, locals: &HashSet<LocalId>, params: &HashSet<ParamId>) -> bool {
        match self {
            Needs::Refuted => false,
            Needs::AllOf {
                locals: wanted_locals,
                params: wanted_params,
            } => {
                let locals_proven = wanted_locals.iter().all(|id| locals.contains(id));
                let params_proven = wanted_params.iter().all(|id| params.contains(id));
                locals_proven && params_proven
            }
        }
    }

    /// Post these needs on `node` of `system`, each local and parameter
    /// answered by the caller's [`Backing`].
    pub(super) fn post(
        &self,
        system: &mut Requirements,
        node: usize,
        local: impl Fn(LocalId) -> Backing,
        param: impl Fn(ParamId) -> Backing,
    ) {
        let Needs::AllOf { locals, params } = self else {
            system.refute(node);
            return;
        };
        let backings = locals
            .iter()
            .map(|id| local(*id))
            .chain(params.iter().map(|id| param(*id)));
        for backing in backings {
            match backing {
                Backing::Established => {}
                Backing::Node(need) => system.require(node, need),
                Backing::Unproven => system.refute(node),
            }
        }
    }
}

/// What stands behind one needed local or parameter in a system being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Backing {
    /// Already known non-null: nothing to require.
    Established,
    /// Non-null exactly when this node of the system holds.
    Node(usize),
    /// Nobody proves it.
    Unproven,
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::HirCastExpr;

    use super::super::test_support::{all_of, body, expr, fresh, global, null, param, read};
    use super::*;

    #[test]
    fn test_needs_of_a_fresh_value_is_unconditional() {
        assert_eq!(Needs::of(&fresh()), all_of(&[], &[]));
    }

    #[test]
    fn test_needs_of_a_binding_read_names_that_binding() {
        assert_eq!(Needs::of(&read(3)), all_of(&[3], &[]));
        assert_eq!(Needs::of(&param(2)), all_of(&[], &[2]));
    }

    #[test]
    fn test_needs_of_an_unvouched_value_is_refuted() {
        assert_eq!(Needs::of(&null()), Needs::Refuted);
        assert_eq!(Needs::of(&global()), Needs::Refuted);
    }

    /// A block with no tail value yields nothing a reader could hold.
    #[test]
    fn test_needs_of_a_block_without_a_tail_is_refuted() {
        let empty = expr(HirExprKind::Block(Box::new(body(vec![]))));
        assert_eq!(Needs::of(&empty), Needs::Refuted);
    }

    /// A cast carries the nullability of its operand.
    #[test]
    fn test_needs_of_a_cast_are_those_of_its_operand() {
        let cast_of = |inner: HirExpr| {
            expr(HirExprKind::Cast(HirCastExpr {
                expr: Box::new(inner),
                to: HirType::I64,
                kind: CastKind::Reinterpret,
                signedness: ScalarSignedness::default(),
                narrowing_fit: Default::default(),
            }))
        };
        assert_eq!(Needs::of(&cast_of(read(0))), all_of(&[0], &[]));
        assert_eq!(Needs::of(&cast_of(global())), Needs::Refuted);
    }

    #[test]
    fn test_needs_met_by_asks_for_every_named_binding() {
        let needs = all_of(&[1, 2], &[3]);
        let locals = |ids: &[u32]| ids.iter().copied().map(LocalId::new).collect();
        let params = |ids: &[u32]| ids.iter().copied().map(ParamId::new).collect();
        assert!(needs.met_by(&locals(&[1, 2, 9]), &params(&[3])));
        assert!(!needs.met_by(&locals(&[1]), &params(&[3])));
        assert!(!needs.met_by(&locals(&[1, 2]), &params(&[])));
        assert!(all_of(&[], &[]).met_by(&locals(&[]), &params(&[])));
        assert!(!Needs::Refuted.met_by(&locals(&[1, 2]), &params(&[3])));
    }

    #[test]
    fn test_needs_joined_with_an_unvouched_value_stay_refuted() {
        let mut needs = Needs::of(&read(1));
        needs.and_value(&null());
        needs.and_value(&read(2));
        assert_eq!(needs, Needs::Refuted);
    }

    #[test]
    fn test_needs_post_translates_each_backing() {
        // Node 0 needs local 5 (node 1) and parameter 6 (established).
        let mut system = Requirements::over(2);
        all_of(&[5], &[6]).post(
            &mut system,
            0,
            |_| Backing::Node(1),
            |_| Backing::Established,
        );
        assert_eq!(system.holding(), vec![true, true]);
        system.refute(1);
        assert_eq!(system.holding(), vec![false, false]);
    }

    #[test]
    fn test_needs_post_unproven_backing_or_refuted_needs_refute_the_node() {
        let mut unproven = Requirements::over(1);
        all_of(&[], &[6]).post(
            &mut unproven,
            0,
            |_| Backing::Established,
            |_| Backing::Unproven,
        );
        assert_eq!(unproven.holding(), vec![false]);

        let mut refuted = Requirements::over(1);
        Needs::Refuted.post(
            &mut refuted,
            0,
            |_| Backing::Established,
            |_| Backing::Established,
        );
        assert_eq!(refuted.holding(), vec![false]);
    }
}
