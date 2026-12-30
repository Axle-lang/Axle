//! What evaluating one expression does, given what the code around it makes of
//! the value.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch};
use axle_hir::visitor::{walk_hir_expr, walk_hir_pattern, HirVisit};

use axle_sema_facts::ownership::retention::ConstructorArgument;

use crate::hir_analyses::alloc_routing::array_buffer_strategy;

use super::model::Effect;
use super::{EffectWalk, Use, Walked};

impl EffectWalk<'_> {
    pub(super) fn value(&mut self, expr: &HirExpr, used: Use) {
        match &expr.kind {
            HirExprKind::Local(local) => self.read(*local, used),
            HirExprKind::Cast(cast) => self.value(&cast.expr, used),
            HirExprKind::Block(block) => self.block_value(block, used),
            HirExprKind::Assign(store) => {
                self.store(&store.target, &store.value);
                match store.target {
                    HirLValue::Local(local) => self.read(local, used),
                    HirLValue::Param(_)
                    | HirLValue::Field { .. }
                    | HirLValue::Index { .. }
                    | HirLValue::Deref(_)
                    | HirLValue::Error => self.nothing_followed(used),
                }
            }
            HirExprKind::Ternary(choice) => {
                self.value(&choice.cond, Use::LookedAt);
                let arms = [&choice.then_expr, &choice.else_expr]
                    .map(|arm| self.apart(|walk| walk.value(arm, used)));
                self.one_of(arms.into());
            }
            HirExprKind::NullCoalesce(choice) => {
                let present = self.apart(|walk| walk.value(&choice.lhs, used));
                let absent = self.apart(|walk| {
                    walk.value(&choice.lhs, Use::LookedAt);
                    walk.value(&choice.rhs, used);
                });
                self.one_of(vec![present, absent]);
            }
            HirExprKind::LogicBinary(logic) => {
                self.value(&logic.lhs, Use::LookedAt);
                let second = self.apart(|walk| walk.value(&logic.rhs, Use::LookedAt));
                self.one_of(vec![second, Vec::new()]);
                self.nothing_followed(used);
            }
            HirExprKind::Match(chosen) => self.match_value(chosen, used),
            HirExprKind::Field(read) | HirExprKind::SafeField(read) => {
                self.value(&read.receiver, Use::LookedAt);
                self.nothing_followed(used);
            }
            HirExprKind::Index(read) => {
                self.value(&read.receiver, Use::LookedAt);
                self.value(&read.idx, Use::LookedAt);
                self.nothing_followed(used);
            }
            HirExprKind::ArrayLen(read) => {
                self.value(&read.receiver, Use::LookedAt);
                self.nothing_followed(used);
            }
            HirExprKind::TypeCheck(test) => {
                self.value(&test.expr, Use::LookedAt);
                self.nothing_followed(used);
            }
            HirExprKind::CmpBinary(test) => {
                self.value(&test.lhs, Use::LookedAt);
                self.value(&test.rhs, Use::LookedAt);
                self.nothing_followed(used);
            }
            HirExprKind::Call(call) => {
                self.arguments(call, &expr.ty);
                self.result(expr, used);
            }
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                self.constructor_arguments(self.returns.facts.allocation_ctor_args(expr));
                self.result(expr, used);
            }
            // A body is written per instance: no `match type` outlives it.
            HirExprKind::MatchType(_) | HirExprKind::Error => self.walked = Walked::InPart,
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_) => {
                walk_hir_expr(self, expr);
                self.result(expr, used);
            }
        }
    }

    /// What a constructor, run by a `new` or by a `super(…)`, does with `args`.
    pub(super) fn constructor_arguments(&mut self, args: Vec<ConstructorArgument<'_>>) {
        for argument in args {
            let used = match argument.retains() {
                true => Use::GivenAway,
                false => Use::LookedAt,
            };
            self.value(argument.value, used);
        }
    }

    pub(super) fn read(&mut self, local: LocalId, used: Use) {
        match used {
            Use::Named(name) => self.effects.push(Effect::Copy { name, of: local }),
            Use::LookedAt => {}
            Use::GivenAway => self.effects.push(Effect::HandOver { name: local }),
        }
    }

    /// The value is nothing this walk follows, so the name it lands in holds
    /// nothing followed either.
    pub(super) fn nothing_followed(&mut self, used: Use) {
        match used {
            Use::Named(name) => self.effects.push(Effect::Clear { name }),
            Use::LookedAt | Use::GivenAway => {}
        }
    }

    /// The value `expr` computes, once its operands ran.
    fn result(&mut self, expr: &HirExpr, used: Use) {
        match used {
            Use::Named(name) if self.makes_storage(expr) => {
                let site = self.places.site(expr.id, expr.span);
                self.effects.push(Effect::Make { name, site });
            }
            Use::Named(_) | Use::LookedAt | Use::GivenAway => self.nothing_followed(used),
        }
    }

    /// Whether `expr` delivers an object or an array that a release statement of
    /// this body has to give back: made on the heap here, or handed over by a
    /// call. A counted handle, a string and a value with no header are released
    /// by other means, and are not followed.
    fn makes_storage(&self, expr: &HirExpr) -> bool {
        if let HirExprKind::HeapAlloc(_) = &expr.kind {
            return true;
        }
        if let HirExprKind::Call(call) = &expr.kind {
            return is_released_whole(&expr.ty) && self.returns.hands_over(&call.target);
        }
        array_buffer_strategy(expr).is_some_and(is_a_heap_tier)
    }

    fn arguments(&mut self, call: &HirCallExpr, result: &HirType) {
        for (position, argument) in call.args.iter().enumerate() {
            let lent = self.returns.facts.lends_arg(&call.target, position, result);
            let used = match lent {
                true => Use::LookedAt,
                false => Use::GivenAway,
            };
            self.value(argument, used);
        }
    }

    /// `target = value`: the place is found first, then the value.
    fn store(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(local) => self.value(value, Use::Named(*local)),
            HirLValue::Field { receiver, .. } => {
                self.value(receiver, Use::LookedAt);
                self.value(value, Use::GivenAway);
            }
            HirLValue::Index { receiver, idx, .. } => {
                self.value(receiver, Use::LookedAt);
                self.value(idx, Use::LookedAt);
                self.value(value, Use::GivenAway);
            }
            HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {
                self.visit_lvalue(target);
                self.value(value, Use::GivenAway);
            }
        }
    }

    fn match_value(&mut self, chosen: &HirMatch, used: Use) {
        self.value(&chosen.scrutinee, Use::LookedAt);
        let arms = chosen
            .arms
            .iter()
            .map(|arm| {
                self.apart(|walk| {
                    walk_hir_pattern(walk, &arm.pattern);
                    if let Some(guard) = &arm.guard {
                        walk.value(guard, Use::LookedAt);
                    }
                    walk.value(&arm.body, used);
                })
            })
            .collect();
        self.one_of(arms);
    }
}

/// Whether a value of type `ty` is one allocation a single statement releases.
fn is_released_whole(ty: &HirType) -> bool {
    let held = ty.peel_nullable();
    held.owned_object_class().is_some() || held.is_dynamic_array()
}

/// Whether a buffer of this tier is given back by a statement, and not by the
/// end of a frame or of an arena.
fn is_a_heap_tier(tier: HirAllocStrategy) -> bool {
    match tier {
        HirAllocStrategy::LibcUnzeroed
        | HirAllocStrategy::LibcZeroed
        | HirAllocStrategy::HugeUnzeroed
        | HirAllocStrategy::HugeZeroed => true,
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::StdlibFfiHandle => false,
    }
}
