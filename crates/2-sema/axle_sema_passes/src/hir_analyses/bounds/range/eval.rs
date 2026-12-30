//! The abstract interpreter's expression evaluator.
//!
//! [`eval`] computes an expression's abstract [`Interval`] while **threading
//! the environment through every embedded write** (assignments, `++` and
//! compound ops are expressions) and, in a `RangeMode::Stamp` round, elides the
//! bounds check on any index it proves within `[0, N)` of a static-length
//! receiver. Every rule over-approximates: what it cannot model is ⊤, so an
//! unproven index stays `Checked`. It only ever writes `Elided`, never
//! `Checked`, so an index already proven at lowering is left untouched.
//!
//! Walking an assignment *target*, and the shared rule that decides an index's
//! bounds check, are [`super::place`]: this file answers what an expression's
//! value is.
//!
//! The two positions that carry a proven interval — a call argument and a
//! `Div` / `Mod` operand — write it on the node too, through [`super::carry`];
//! an index and a range bound are recorded in `nonneg_values` only.
//! Every `>= 0` / index-fits verdict is the single reader's
//! (`hir_analyses::nonneg_facts`): it refuses the ⊥ that a guard contradicting
//! the converged loop head leaves behind — a reachability claim, not a bound.

use std::mem;

use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp, UnaryOp};
use axle_interval::Interval;

use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind, HirLValue};

use axle_sema_facts::int::transfers;
use axle_sema_facts::int::ty_range::{fit_or_top, int_type_range};

use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};
use crate::hir_analyses::range::edge::{self, Edge};
use crate::hir_analyses::range::env::{env_get, env_set, join_env, param_get, Env};
use crate::hir_analyses::range::interp::exec_block;
use crate::hir_analyses::range::place::{maybe_elide, stamp_lvalue};
use crate::hir_analyses::range::{carry, remainder, window, RangeCtx, RangeMode};

/// Descend into an operand whose *result* the interval domain cannot bound —
/// a dereference, a handle probe, an `arr.length`. The walk still matters (the
/// operand's own sub-expressions get stamped), only the answer is ⊤.
fn descend_opaque(ctx: &RangeCtx, env: &mut Env, inner: &mut HirExpr, mode: RangeMode) -> Interval {
    eval(ctx, env, inner, mode);
    Interval::top()
}

/// [`descend_opaque`] over every operand of a node, in the order they run.
fn descend_each<'e>(
    ctx: &RangeCtx,
    env: &mut Env,
    operands: impl IntoIterator<Item = &'e mut HirExpr>,
    mode: RangeMode,
) -> Interval {
    for operand in operands {
        eval(ctx, env, operand, mode);
    }
    Interval::top()
}

/// Abstractly evaluate `expr`, updating `env` for any embedded store and
/// (in `RangeMode::Stamp`) eliding provably-in-bounds index checks. Returns the
/// expression's abstract value (⊤ when unmodelled).
pub(crate) fn eval(ctx: &RangeCtx, env: &mut Env, expr: &mut HirExpr, mode: RangeMode) -> Interval {
    // The value range of this expression's own result type, used to decide
    // whether a narrowing cast preserves its operand's range. Captured here
    // (an owned, Copy `Option`) so the `&mut expr.kind` match below can still
    // read it without a borrow conflict.
    let self_ty_range = int_type_range(&expr.ty);
    // The width an integer `+= -= *=`, `++ --` or `-x` computes in: its own type.
    let self_int_kind = expr.ty.int_kind();
    match &mut expr.kind {
        // Yields no value, so nothing bounds it — `top` is exact, not conservative.
        // The walk still happens (`descend_opaque`) because the interpreter threads
        // `env` through embedded writes, which a bounds-check elision must not skip.
        HirExprKind::Prefetch(inner) => descend_opaque(ctx, env, inner, mode),
        HirExprKind::IntLiteral(n) => Interval::constant(*n),
        // A size or an offset in bytes. The value is the target's and is not
        // known here, but its sign is: no record is a negative number of
        // bytes long. Saying so lets a `buf[sizeof<T>() + i]` keep whatever
        // the rest of the expression proves instead of collapsing to `top`.
        HirExprKind::LayoutQuery(_) => Interval::range(0, axle_interval::POS_INF),
        HirExprKind::Local(id) => env_get(env, ctx, *id),
        // A parameter read carries its seed (see `param_range`) and what the guards
        // on the path narrowed it to.
        HirExprKind::Param(id) => param_get(env, ctx, *id),

        HirExprKind::Index(i) => {
            eval(ctx, env, &mut i.receiver, mode);
            let idx_iv = eval(ctx, env, &mut i.idx, mode);
            if mode.stamps() {
                ctx.mark_operand_if_nonneg(i.idx.id, idx_iv);
                if let Some(verdict) = maybe_elide(&i.receiver, idx_iv, i.len_source) {
                    i.set_check(verdict);
                }
            }
            ctx.cell_read(&i.receiver, self_ty_range)
        }

        HirExprKind::ArithBinary(b) => {
            let l = eval(ctx, env, &mut b.lhs, mode);
            let r = eval(ctx, env, &mut b.rhs, mode);
            // Both operands proven `>= 0` ⇒ codegen may pick `udiv`/`urem`
            // (shorter than the signed magic sequence); one side is not enough
            // for value-equivalence. That choice rests on the two operand claims
            // `carry::div_operands` states on the node, so the recording below
            // is free to be one-sided: the divisor's interval is what
            // `positive_range` reads to prove `>= 1`, whatever the dividend is.
            if mode.stamps() && b.op.is_division() {
                let dividend = interval_proves_nonneg(l, SRC_RANGE).then_some(l);
                let divisor = interval_proves_nonneg(r, SRC_RANGE).then_some(r);
                if let Some(divisor) = divisor {
                    ctx.mark_nonneg(b.rhs.id, divisor);
                }
                if let Some(dividend) = dividend {
                    ctx.mark_nonneg(b.lhs.id, dividend);
                }
                carry::div_operands(b, dividend, divisor);
            }
            if mode.stamps() {
                carry::arith_fit(b, (l, r));
            }
            remainder::arith_binary(ctx, env, b, (l, r), self_ty_range)
        }

        HirExprKind::BitBinary(b) => {
            let l = eval(ctx, env, &mut b.lhs, mode);
            let r = eval(ctx, env, &mut b.rhs, mode);
            transfers::bit_binary(b, l, r, self_ty_range)
        }

        HirExprKind::Unary(u) => {
            let v = eval(ctx, env, &mut u.operand, mode);
            if mode.stamps() {
                carry::neg_fit(u, self_int_kind, v);
            }
            match u.op {
                // `-x` wraps at `INT_MIN` (`-INT_MIN == INT_MIN`), so confine
                // the negated interval to the result type.
                UnaryOp::Neg => fit_or_top(v.neg(), self_ty_range),
                UnaryOp::LogicalNot | UnaryOp::BitNot => Interval::top(),
            }
        }

        HirExprKind::Cast(c) => {
            let v = eval(ctx, env, &mut c.expr, mode);
            // The operand fitting the narrower target is also the witness codegen
            // needs for `nsw`, so it is stamped here rather than re-derived.
            if mode.stamps() && c.kind.is_range_tested() {
                carry::narrowing_fit(c, v, self_ty_range);
            }
            // A store check into a bounded slot is dropped on the same evidence
            // the slot's window is later read back as a premise.
            if mode.proves_windows() {
                window::discharge_proven_window(c, v);
            }
            transfers::int_cast(c, v)
        }

        HirExprKind::Assign(a) => {
            // The place first: codegen resolves a store's target, and runs its
            // guard, before evaluating the value — so an index the value writes
            // is sized from the value it holds at the guard, not after it.
            stamp_lvalue(ctx, env, &mut a.target, mode);
            let v = eval(ctx, env, &mut a.value, mode);
            if let HirLValue::Local(id) = &a.target {
                env_set(env, ctx, *id, v);
            }
            v
        }

        HirExprKind::Compound(c) => {
            // Place before value, as for `Assign` above.
            stamp_lvalue(ctx, env, &mut c.target, mode);
            let rv = eval(ctx, env, &mut c.value, mode);
            if let Some(id) = c.target.as_local() {
                let cur = env_get(env, ctx, id);
                if mode.stamps() {
                    carry::compound_fit(c, self_int_kind, cur, rv);
                }
                let next = match c.op {
                    CompoundOp::Arith(ArithOp::Add) => cur.add(rv),
                    CompoundOp::Arith(ArithOp::Sub) => cur.sub(rv),
                    _ => Interval::top(),
                };
                env_set(env, ctx, id, next);
                // Read back the stored value: `env_set` confined it to the
                // local's width, so an inline `arr[d += C]` sees the wrap-safe
                // interval, not the raw math one.
                env_get(env, ctx, id)
            } else {
                Interval::top()
            }
        }

        HirExprKind::IncDec(d) => {
            stamp_lvalue(ctx, env, &mut d.target, mode);
            if let Some(id) = d.target.as_local() {
                let cur = env_get(env, ctx, id);
                if mode.stamps() {
                    carry::inc_dec_fit(d, self_int_kind, cur);
                }
                let one = Interval::constant(1);
                let next = match d.op {
                    IncDecOp::PreInc | IncDecOp::PostInc => cur.add(one),
                    IncDecOp::PreDec | IncDecOp::PostDec => cur.sub(one),
                };
                env_set(env, ctx, id, next);
                // Post-inc/dec yields the OLD value (already width-confined by the
                // read producing `cur`); pre-inc/dec yields the UPDATED value, read
                // back from the env so it carries `env_set`'s two's-complement clamp.
                match d.op {
                    IncDecOp::PreInc | IncDecOp::PreDec => env_get(env, ctx, id),
                    IncDecOp::PostInc | IncDecOp::PostDec => cur,
                }
            } else {
                Interval::top()
            }
        }

        HirExprKind::Ternary(t) => {
            eval(ctx, env, &mut t.cond, mode);
            // Each arm runs only on its edge of the condition, as an `if`'s block does.
            let mut then_env = edge::edge_env(ctx, env, &t.cond, Edge::Taken);
            let mut else_env = edge::edge_env(ctx, env, &t.cond, Edge::NotTaken);
            let tv = eval(ctx, &mut then_env, &mut t.then_expr, mode);
            let ev = eval(ctx, &mut else_env, &mut t.else_expr, mode);
            *env = join_env(&then_env, &else_env);
            tv.join(ev)
        }

        HirExprKind::Match(m) => {
            eval(ctx, env, &mut m.scrutinee, mode);
            let mut merged: Option<Env> = None;
            let mut val = Interval::empty();
            for arm in &mut m.arms {
                let mut ae = env.clone();
                if let Some(g) = &mut arm.guard {
                    eval(ctx, &mut ae, g, mode);
                }
                val = val.join(eval(ctx, &mut ae, &mut arm.body, mode));
                merged = Some(match merged {
                    Some(prev) => join_env(&prev, &ae),
                    None => ae,
                });
            }
            if let Some(m2) = merged {
                *env = m2;
            }
            // Guard the degenerate zero-arm case: ⊥ vacuously "fits" any
            // length, so never let it reach an index proof.
            if val.is_empty() {
                Interval::top()
            } else {
                val
            }
        }

        HirExprKind::MatchType(m) => {
            let mut merged: Option<Env> = None;
            for arm in &mut m.arms {
                let mut arm_env = env.clone();
                eval(ctx, &mut arm_env, &mut arm.body, mode);
                merged = Some(match merged {
                    Some(previous) => join_env(&previous, &arm_env),
                    None => arm_env,
                });
            }
            if let Some(after) = merged {
                *env = after;
            }
            Interval::top()
        }

        HirExprKind::NullCoalesce(nc) => {
            eval(ctx, env, &mut nc.lhs, mode);
            let mut rhs_env = env.clone();
            eval(ctx, &mut rhs_env, &mut nc.rhs, mode);
            *env = join_env(env, &rhs_env);
            Interval::top()
        }

        // Blocks in value position — thread the env through; block value ⊤.
        HirExprKind::Block(b) => {
            let out = exec_block(ctx, b, mem::take(env), mode);
            *env = out;
            Interval::top()
        }

        // The callee's summary, read only for a target naming one body and only
        // when it fits the call's own type: a result wider than the type could
        // wrap on the way out. A call stamped as a signed `min` / `max` returns one
        // of its two operands, so its range is the transfer over theirs.
        HirExprKind::Call(c) => {
            let int_args = carry::call_args(ctx, env, c, mode);
            let value = match (c.effect.int_extremum(), int_args.as_slice()) {
                // Both operands are values of the call's own type, so its window
                // bounds each of them even where the interpreter holds an unseeded
                // parameter at ⊤: `x.min(27)` is `[MIN, 27]`, not an unknown that
                // the next `.max(0)` could not narrow.
                (Some(extremum), [lhs, rhs]) => {
                    let within = |iv: Interval| self_ty_range.map_or(iv, |w| iv.meet(w));
                    extremum.over(within(*lhs), within(*rhs))
                }
                _ => ctx.callees.return_range(&c.target, &int_args),
            };
            fit_or_top(value, self_ty_range)
        }

        // Containers: descend to reach nested index sites; value is ⊤.
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &mut a.args {
                eval(ctx, env, arg, mode);
            }
            Interval::top()
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &mut a.args {
                eval(ctx, env, arg, mode);
            }
            Interval::top()
        }
        HirExprKind::NewArray(m) => {
            let count = eval(ctx, env, &mut m.count, mode);
            // The element count is a *role* a consumer asks about, like a division
            // operand or a call argument, and it reaches `nonneg_values` only if
            // recorded here — an absent entry reads as "unproven", never "not asked".
            // The whole interval travels, not just the sign: the upper bound.
            if mode.stamps() && m.count.ty.is_integer() && interval_proves_nonneg(count, SRC_RANGE)
            {
                ctx.mark_nonneg(m.count.id, count);
            }
            Interval::top()
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            eval(ctx, env, value, mode);
            eval(ctx, env, count, mode);
            Interval::top()
        }
        HirExprKind::HeapArrayInit { elements, .. } => descend_each(ctx, env, elements, mode),
        HirExprKind::ArrayConcat { segments, .. } => {
            let elements = segments.iter_mut().map(|segment| match segment {
                HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
            });
            descend_each(ctx, env, elements, mode)
        }
        HirExprKind::StructInit(s) => {
            descend_each(ctx, env, s.fields.iter_mut().map(|f| &mut f.value), mode)
        }
        HirExprKind::ArrayInit(v) | HirExprKind::TupleInit(v) => descend_each(ctx, env, v, mode),
        HirExprKind::EnumCtor { payload, .. } => descend_each(ctx, env, payload, mode),
        HirExprKind::StringConcat { parts } => descend_each(ctx, env, parts, mode),
        HirExprKind::Field(f) => {
            eval(ctx, env, &mut f.receiver, mode);
            ctx.field_read(f, self_ty_range)
        }
        // A null receiver short-circuits to a value that is no integer of the
        // window, so the safe form stays unbounded.
        HirExprKind::SafeField(f) => {
            eval(ctx, env, &mut f.receiver, mode);
            Interval::top()
        }
        // `r.start` / `r.end` of a range held in a binding read what the binding
        // was initialised with; any other tuple read is ⊤.
        HirExprKind::TupleAccess { base, index } => {
            eval(ctx, env, base, mode);
            ctx.held_range_end(env, base, *index)
                .unwrap_or(Interval::top())
        }
        HirExprKind::CmpBinary(b) => {
            eval(ctx, env, &mut b.lhs, mode);
            eval(ctx, env, &mut b.rhs, mode);
            Interval::top()
        }
        HirExprKind::LogicBinary(b) => {
            edge::eval_logic_operands(ctx, env, b, mode);
            Interval::top()
        }
        HirExprKind::RangeBinary(r) => {
            let lo = eval(ctx, env, &mut r.lo, mode);
            let hi = eval(ctx, env, &mut r.hi, mode);
            if mode.stamps() {
                ctx.mark_operand_if_nonneg(r.lo.id, lo);
                ctx.mark_operand_if_nonneg(r.hi.id, hi);
            }
            Interval::top()
        }
        HirExprKind::ArrayLen(l) => descend_opaque(ctx, env, &mut l.receiver, mode),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner)
        | HirExprKind::HandleIsAlive(inner) => descend_opaque(ctx, env, inner, mode),
        HirExprKind::Spawn(spawn) => descend_opaque(ctx, env, &mut spawn.call, mode),
        HirExprKind::TryUnwrapShared(u) => descend_opaque(ctx, env, &mut u.inner, mode),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            descend_opaque(ctx, env, inner, mode)
        }
        HirExprKind::TypeCheck(t) => descend_opaque(ctx, env, &mut t.expr, mode),
        HirExprKind::Await(a) => descend_opaque(ctx, env, &mut a.future, mode),
        HirExprKind::HandleIsDone(wait) => {
            if let Some(deadline) = &mut wait.deadline {
                eval(ctx, env, deadline, mode);
            }
            descend_opaque(ctx, env, &mut wait.handle, mode)
        }
        HirExprKind::AwaitTimeout(at) => {
            descend_each(ctx, env, [&mut *at.future, &mut *at.deadline], mode)
        }
        HirExprKind::CoroCreate(cc) => descend_each(ctx, env, &mut cc.args, mode),
        HirExprKind::JoinCreate(jc) => descend_opaque(ctx, env, &mut jc.futures, mode),

        // True leaves with no sub-expression and no integer bound to
        // contribute: everything unknown ⇒ ⊤.
        HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::SelfExpr
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => Interval::top(),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, MethodId, TypeId};
    use axle_hir_core::ops::BitOp;
    use axle_hir_core::positions::{FieldIndex, TraitMethodIndex};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, FieldSlot, HirLenSource, IndexSignedness, IntExtremum,
    };

    use axle_hir::expr::{HirArithBinary, HirCallTarget};
    use axle_hir::program::HirReturnBound;

    use super::*;
    use crate::hir_analyses::range::{CalleeSummaries, RangeCtx};

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    /// An `i64` node at the lowest id a minter issues.
    ///
    /// Not `HirNodeId::new(0)`: that is `HirNodeId::SYNTHETIC`, which no minter
    /// hands out and which the recorders refuse as a key. A test tree carrying
    /// it asserts against a key real sema never files under — the hand-built-HIR
    /// trap, in the smallest possible form.
    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::FIRST, Span::dummy(), HirType::I64, kind)
    }

    /// An `i64` node with an explicit id — the recording map is keyed by id, so
    /// a test about *which* node was recorded needs them distinct.
    fn node_at(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I64, kind)
    }

    /// `local(0) / local(1)` at node 10, its operands at 11 and 12.
    fn div_of_locals() -> HirExpr {
        node_at(
            10,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Div,
                lhs: Box::new(node_at(11, HirExprKind::Local(LocalId::new(0)))),
                rhs: Box::new(node_at(12, HirExprKind::Local(LocalId::new(1)))),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    /// Evaluate `div_of_locals` with the two locals bound to `lhs` / `rhs`, and
    /// report what the stamping pass recorded about the divisor node.
    fn divisor_record(lhs: Interval, rhs: Interval) -> Option<Interval> {
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(0), lhs);
        env.set(LocalId::new(1), rhs);
        let mut e = div_of_locals();
        eval(&ctx, &mut env, &mut e, RangeMode::Stamp);
        let recorded = ctx.nonneg.borrow();
        recorded.get(&HirNodeId::new(12)).copied()
    }

    /// The contradiction a loop guard leaves on a state it cannot reach: a
    /// divisor narrowed to ⊥. ⊥ is *vacuously* non-negative, so reading it as a
    /// proof records a bound that `positive_range` then reads as `>= 1` and
    /// drops the division's guard on — handing `x / 0` and `INT_MIN / -1` to the
    /// hardware. Nothing may be recorded for it.
    #[test]
    fn test_eval_div_empty_divisor_records_nothing() {
        assert!(
            Interval::empty().is_nonneg(),
            "the lattice reading of ⊥ is vacuously non-negative"
        );
        assert_eq!(
            divisor_record(Interval::range(0, 100), Interval::empty()),
            None
        );
    }

    /// The precision half, on the same fixture: a satisfiable non-negative
    /// divisor is still recorded with its full bound. A refusal that swept every
    /// interval would pass the test above and fail here.
    #[test]
    fn test_eval_div_satisfiable_divisor_still_records_its_bound() {
        assert_eq!(
            divisor_record(Interval::range(0, 100), Interval::range(1, 4)),
            Some(Interval::range(1, 4))
        );
    }

    /// The divisor is recorded on its own node whenever it is proven, because
    /// `positive_range` reads it alone; a dividend of unknown sign must not
    /// hide it.
    #[test]
    fn test_eval_div_divisor_is_recorded_though_the_dividend_is_unknown() {
        assert_eq!(
            divisor_record(Interval::top(), Interval::range(1, 8)),
            Some(Interval::range(1, 8))
        );
    }

    /// `arr[i]` on an `i32[8]` receiver at node 20, the index `i` (local 1) at
    /// node 22.
    fn index_site() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(20),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                receiver: Box::new(HirExpr::new(
                    HirNodeId::new(21),
                    Span::dummy(),
                    HirType::Array {
                        elem: Box::new(HirType::I32),
                        size: ArraySize::Static(8),
                    },
                    HirExprKind::Local(LocalId::new(0)),
                )),
                idx: Box::new(node_at(22, HirExprKind::Local(LocalId::new(1)))),
                idx_signedness: IndexSignedness::Signed,
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                // The stamp lowering gives a static `i32[8]` receiver. The
                // pass reads it, so a fixture without one would exercise a
                // shape sema never produces.
                len_source: HirLenSource::Const(8),
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// Evaluate `index_site` with `i` bound to `idx`, and report the bounds
    /// policy the stamping pass left on it.
    fn index_check(idx: Interval) -> BoundsCheckPolicy {
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(1), idx);
        let mut e = index_site();
        eval(&ctx, &mut env, &mut e, RangeMode::Stamp);
        let HirExprKind::Index(i) = &e.kind else {
            unreachable!("the fixture expression is an index");
        };
        i.check.value
    }

    /// What the stamping pass recorded about the index operand of `index_site`
    /// when `i` is bound to `idx`.
    fn index_operand_record(idx: Interval) -> Option<Interval> {
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(1), idx);
        eval(&ctx, &mut env, &mut index_site(), RangeMode::Stamp);
        let recorded = ctx.nonneg.borrow();
        recorded.get(&HirNodeId::new(22)).copied()
    }

    #[test]
    fn test_eval_index_operand_proven_nonneg_is_recorded() {
        assert_eq!(
            index_operand_record(Interval::range(0, 255)),
            Some(Interval::range(0, 255))
        );
    }

    #[test]
    fn test_eval_index_operand_unproven_or_empty_is_not_recorded() {
        assert_eq!(index_operand_record(Interval::top()), None);
        assert_eq!(index_operand_record(Interval::range(-1, 7)), None);
        assert_eq!(index_operand_record(Interval::empty()), None);
    }

    /// A bounded field is read through the table of declared field windows, and
    /// only through it: the same read with no entry is ⊤.
    #[test]
    fn test_eval_field_read_answers_its_declared_window() {
        let field = |origin: TypeId, index: FieldIndex| {
            node(HirExprKind::Field(axle_hir::expr::HirFieldExpr::new(
                Box::new(node(HirExprKind::Local(LocalId::new(0)))),
                index,
                origin,
            )))
        };
        let with_window = RangeCtx {
            callees: CalleeSummaries::default().with_field_windows([(
                FieldSlot {
                    origin: CLASS,
                    index: FieldIndex::new(2),
                },
                Interval::range(0, 27),
            )]),
            ..ctx()
        };
        let read = |ctx: &RangeCtx, origin: TypeId, index: FieldIndex| {
            eval(
                ctx,
                &mut Env::new(),
                &mut field(origin, index),
                RangeMode::Measure,
            )
        };
        assert_eq!(
            read(&with_window, CLASS, FieldIndex::new(2)),
            Interval::range(0, 27)
        );
        assert_eq!(
            read(&with_window, CLASS, FieldIndex::new(1)),
            Interval::top()
        );
        assert_eq!(
            read(&with_window, TypeId::new(4), FieldIndex::new(2)),
            Interval::top()
        );
        assert_eq!(read(&ctx(), CLASS, FieldIndex::new(2)), Interval::top());
    }

    /// A window the read's own type cannot hold is no bound on that read.
    #[test]
    fn test_eval_field_read_window_wider_than_the_read_type_is_top() {
        let wide = RangeCtx {
            callees: CalleeSummaries::default().with_field_windows([(
                FieldSlot {
                    origin: CLASS,
                    index: FieldIndex::new(0),
                },
                Interval::range(0, 1 << 40),
            )]),
            ..ctx()
        };
        let mut narrow = HirExpr::new(
            HirNodeId::FIRST,
            Span::dummy(),
            HirType::I32,
            HirExprKind::Field(axle_hir::expr::HirFieldExpr::new(
                Box::new(node(HirExprKind::Local(LocalId::new(0)))),
                FieldIndex::new(0),
                CLASS,
            )),
        );
        assert_eq!(
            eval(&wide, &mut Env::new(), &mut narrow, RangeMode::Measure),
            Interval::top()
        );
    }

    /// An index narrowed to ⊥ must keep its bounds check: ⊥ is *vacuously*
    /// inside every `[0, N)`, and an elision taken on that reading unguards a
    /// store to memory. This pass only ever writes `Elided`, so a wrong answer
    /// here is not recoverable downstream.
    #[test]
    fn test_eval_index_empty_interval_keeps_the_bounds_check() {
        assert!(
            Interval::empty().fits_index(8),
            "the lattice reading of ⊥ is vacuously in bounds"
        );
        assert_eq!(index_check(Interval::empty()), BoundsCheckPolicy::Checked);
    }

    /// The precision half: a proven index into the same array still elides.
    #[test]
    fn test_eval_index_satisfiable_interval_still_elides() {
        assert_eq!(
            index_check(Interval::range(0, 7)),
            BoundsCheckPolicy::Elided
        );
    }

    fn int_lit(n: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(n))
    }

    #[test]
    fn test_eval_mod_of_nonneg_local_is_bounded_nonneg() {
        // With `seed` proven `[0, +inf)`, `seed % 20000` is `[0, 19999]`.
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(0), Interval::range(0, axle_interval::POS_INF));
        let mut e = node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Mod,
            lhs: Box::new(node(HirExprKind::Local(LocalId::new(0)))),
            rhs: Box::new(int_lit(20000)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }));
        let iv = eval(&ctx, &mut env, &mut e, RangeMode::Measure);
        assert!(
            iv.fits_index(20000),
            "seed % 20000 must fit an array of 20000"
        );
    }

    #[test]
    fn test_eval_unknown_local_is_top() {
        // A local with no proven bound reads as ⊤ — never fits any length.
        let ctx = ctx();
        let mut env = Env::new();
        let mut e = node(HirExprKind::Local(LocalId::new(9)));
        let iv = eval(&ctx, &mut env, &mut e, RangeMode::Measure);
        assert!(!iv.fits_index(10));
    }

    /// Build a one-argument `Call` expression wrapping `arg`, so `eval`'s
    /// `Call` arm exercises the `nonneg_values` recording path under test.
    fn call_with_arg(arg: HirExpr) -> HirExpr {
        node(HirExprKind::Call(axle_hir::expr::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![arg],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    #[test]
    fn test_eval_call_arg_finite_upper_bound_records_full_interval() {
        // A masked index (`i & 1023`) proves the tight `[0, 1023]`, not just
        // the sign — the fact codegen's `expr::args` needs to also emit
        // `assume(arg <= 1023)`.
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(0), Interval::range(0, i128::from(u32::MAX)));
        let arg = node_at(
            42,
            HirExprKind::BitBinary(axle_hir::expr::HirBitBinary {
                signedness: Default::default(),
                op: BitOp::And,
                lhs: Box::new(node(HirExprKind::Local(LocalId::new(0)))),
                rhs: Box::new(int_lit(1023)),
            }),
        );
        let arg_id = arg.id;
        let mut call = call_with_arg(arg);
        eval(&ctx, &mut env, &mut call, RangeMode::Stamp);
        assert_eq!(
            ctx.nonneg.borrow().get(&arg_id).copied(),
            Some(Interval::range(0, 1023)),
            "the recorded interval must carry the mask's tight upper bound"
        );
    }

    #[test]
    fn test_eval_call_arg_unbounded_nonneg_records_infinite_hi() {
        // A widened, never-masked loop-carried value stays `[0, +inf)`:
        // proven non-negative but with no finite upper bound to assume.
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(0), Interval::range(0, axle_interval::POS_INF));
        let arg = node(HirExprKind::Local(LocalId::new(0)));
        let arg_id = arg.id;
        let mut call = call_with_arg(arg);
        eval(&ctx, &mut env, &mut call, RangeMode::Stamp);
        assert_eq!(
            ctx.nonneg.borrow().get(&arg_id).copied(),
            Some(Interval::range(0, axle_interval::POS_INF)),
            "an unmasked non-negative value keeps an unbounded hi"
        );
    }

    #[test]
    fn test_eval_call_arg_unproven_sign_records_nothing() {
        // A local with no proven bound (⊤) is not even proven non-negative,
        // so the call argument must not appear in `nonneg_values` at all —
        // the unsound case a false assume would corrupt.
        let ctx = ctx();
        let mut env = Env::new();
        let arg = node(HirExprKind::Local(LocalId::new(9)));
        let arg_id = arg.id;
        let mut call = call_with_arg(arg);
        eval(&ctx, &mut env, &mut call, RangeMode::Stamp);
        assert!(
            !ctx.nonneg.borrow().contains_key(&arg_id),
            "an unproven argument must not be recorded"
        );
    }

    /// `extremum(local 0, local 1)` as a call stamped the way primitive-method
    /// lowering stamps `a.min(b)`, or unstamped when `extremum` is `None`.
    fn extremum_call(extremum: Option<IntExtremum>) -> HirExpr {
        let mut effect = axle_hir::expr::CallEffect::default();
        effect.set_int_extremum(extremum);
        node(HirExprKind::Call(axle_hir::expr::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![
                node_at(30, HirExprKind::Local(LocalId::new(0))),
                node_at(31, HirExprKind::Local(LocalId::new(1))),
            ],
            callee_span: Span::dummy(),
            effect,
        }))
    }

    fn value_of_extremum(extremum: Option<IntExtremum>, lhs: Interval, rhs: Interval) -> Interval {
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(0), lhs);
        env.set(LocalId::new(1), rhs);
        eval(
            &ctx,
            &mut env,
            &mut extremum_call(extremum),
            RangeMode::Measure,
        )
    }

    #[test]
    fn test_eval_min_call_is_bounded_by_the_smaller_upper_bound() {
        // The clamp shape: an unbounded operand capped by a known one.
        assert_eq!(
            value_of_extremum(
                Some(IntExtremum::Min),
                Interval::range(0, axle_interval::POS_INF),
                Interval::range(0, 7)
            ),
            Interval::range(0, 7)
        );
    }

    #[test]
    fn test_eval_max_call_is_bounded_by_the_larger_lower_bound() {
        assert_eq!(
            value_of_extremum(
                Some(IntExtremum::Max),
                Interval::range(-9, 3),
                Interval::constant(0)
            ),
            Interval::range(0, 3)
        );
    }

    #[test]
    fn test_eval_call_without_an_extremum_stamp_stays_top() {
        assert_eq!(
            value_of_extremum(None, Interval::range(0, 3), Interval::range(0, 7)),
            Interval::top(),
            "a call that is not stamped as min or max is read through its summary only"
        );
    }

    const CLASS: TypeId = TypeId::new(3);
    const SLOT: MethodId = MethodId::new(1);
    const WRAP: FunctionId = FunctionId::new(5);

    /// A context where the method `(CLASS, SLOT)` runs `WRAP`, whose summary says
    /// `result` for arguments inside `premise`.
    fn ctx_summarising_wrap(premise: Interval, result: Interval) -> RangeCtx {
        RangeCtx {
            callees: CalleeSummaries::with(
                [(WRAP, HirReturnBound { premise, result })],
                [((CLASS, SLOT), WRAP)],
            ),
            ..ctx()
        }
    }

    /// `receiver.<target>(local 0)` typed `ty`: the receiver is no integer, so
    /// only local 0 is an integer argument.
    fn call_of(target: HirCallTarget, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(20),
            Span::dummy(),
            ty,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target,
                args: vec![
                    HirExpr::new(
                        HirNodeId::new(21),
                        Span::dummy(),
                        HirType::Bool,
                        HirExprKind::Local(LocalId::new(8)),
                    ),
                    node_at(22, HirExprKind::Local(LocalId::new(0))),
                ],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn wrap_method() -> HirCallTarget {
        HirCallTarget::Method {
            class: CLASS,
            method: SLOT,
        }
    }

    /// What the call evaluates to when local 0 holds `arg`.
    fn value_of_call(ctx: &RangeCtx, mut call: HirExpr, arg: Interval) -> Interval {
        let mut env = Env::new();
        env.set(LocalId::new(0), arg);
        eval(ctx, &mut env, &mut call, RangeMode::Measure)
    }

    #[test]
    fn test_eval_method_call_inside_the_premise_reads_the_summary() {
        let ctx = ctx_summarising_wrap(Interval::range(0, 40), Interval::range(0, 16));
        let call = call_of(wrap_method(), HirType::I32);
        let iv = value_of_call(&ctx, call, Interval::range(0, 16));
        assert_eq!(iv, Interval::range(0, 16));
        assert!(iv.fits_index(17), "[0, 16] fits a 17-cell table");
        assert!(!iv.fits_index(16));
    }

    #[test]
    fn test_eval_method_call_premise_edges_are_inclusive() {
        let ctx = ctx_summarising_wrap(Interval::range(0, 40), Interval::range(0, 16));
        let at = |n: i128| {
            value_of_call(
                &ctx,
                call_of(wrap_method(), HirType::I32),
                Interval::constant(n),
            )
        };
        assert_eq!(at(-1), Interval::top());
        assert_eq!(at(0), Interval::range(0, 16));
        assert_eq!(at(1), Interval::range(0, 16));
        assert_eq!(at(40), Interval::range(0, 16));
        assert_eq!(at(41), Interval::top());
    }

    #[test]
    fn test_eval_method_call_argument_not_established_by_the_site_is_top() {
        let ctx = ctx_summarising_wrap(Interval::range(0, 40), Interval::range(0, 16));
        let call = call_of(wrap_method(), HirType::I32);
        assert_eq!(
            value_of_call(&ctx, call, Interval::top()),
            Interval::top(),
            "an argument the site proved nothing about cannot satisfy a bounded premise"
        );
    }

    #[test]
    fn test_eval_method_call_result_wider_than_the_call_type_is_top() {
        let wide = Interval::range(0, 1 << 40);
        let ctx = ctx_summarising_wrap(Interval::top(), wide);
        let arg = Interval::constant(1);
        assert_eq!(
            value_of_call(&ctx, call_of(wrap_method(), HirType::I32), arg),
            Interval::top(),
            "an i32 call cannot carry a bound only an i64 holds"
        );
        assert_eq!(
            value_of_call(&ctx, call_of(wrap_method(), HirType::I64), arg),
            wide,
            "the same summary at a type that holds it is kept"
        );
    }

    #[test]
    fn test_eval_call_through_a_trait_or_a_function_value_is_top() {
        let ctx = ctx_summarising_wrap(Interval::top(), Interval::range(0, 16));
        let trait_call = HirCallTarget::TraitMethod {
            trait_id: CLASS,
            method_index: TraitMethodIndex::new(0),
        };
        let indirect = HirCallTarget::Indirect(Box::new(node(HirExprKind::FnValue(WRAP))));
        for target in [trait_call, indirect] {
            let described = target.describe();
            assert_eq!(
                value_of_call(&ctx, call_of(target, HirType::I32), Interval::constant(1)),
                Interval::top(),
                "{described}"
            );
        }
    }

    #[test]
    fn test_eval_method_call_of_a_class_without_a_summary_is_top() {
        let ctx = ctx_summarising_wrap(Interval::top(), Interval::range(0, 16));
        let other_class = HirCallTarget::Method {
            class: TypeId::new(4),
            method: SLOT,
        };
        assert_eq!(
            value_of_call(
                &ctx,
                call_of(other_class, HirType::I32),
                Interval::constant(1)
            ),
            Interval::top(),
            "a same-numbered slot of another class is another function"
        );
    }
}
