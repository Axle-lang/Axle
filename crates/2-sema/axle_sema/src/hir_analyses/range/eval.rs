//! The abstract interpreter's expression evaluator — the heart of the
//! value-range analysis.
//!
//! [`eval`] walks an `&mut HirExpr` computing its abstract [`Interval`]
//! while **threading the environment through every embedded write** (Axle
//! assignments / `++` / compound ops are expressions), and, in `stamp`
//! mode, elides the bounds check on any array index it proves within
//! `[0, N)` of a static-length receiver. Every rule over-approximates: an
//! operation it cannot model returns ⊤, so an unproven index keeps its
//! conservative `Checked` policy. `eval` only ever writes
//! `BoundsCheckPolicy::Elided`, never `Checked` — it can tighten a check
//! away but never re-introduce one, so an index already proven at lowering
//! is left untouched.
//!
//! Walking an assignment *target*, and the shared rule that decides an index's
//! bounds check, are [`super::place`]: this file answers what an expression's
//! value is.
//!
//! The two positions that carry a proven interval — a call argument and a
//! `Div` / `Mod` operand — write it on the node too, through [`super::carry`].
//! Every `>= 0` / index-fits verdict is the single reader's
//! (`hir_analyses::nonneg_facts`): it refuses the ⊥ that a guard contradicting
//! the converged loop head leaves behind — a reachability claim, not a bound.

use std::mem;

use axle_hir::{
    ArithOp, CastKind, CompoundOp, HirArraySegment, HirCallTarget, HirExpr, HirExprKind, HirLValue,
    IncDecOp, UnaryOp,
};

use axle_hir_facts::int::transfers;
use axle_hir_facts::int::ty_range::{fit_or_top, int_type_range};
use axle_sema_kernel::interval::Interval;

use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};
use crate::hir_analyses::range::env::{env_get, env_set, join_env, Env};
use crate::hir_analyses::range::interp::exec_block;
use crate::hir_analyses::range::place::{maybe_elide, stamp_lvalue};
use crate::hir_analyses::range::{carry, RangeCtx};

/// Descend into an operand whose *result* the interval domain cannot bound —
/// a dereference, a handle probe, an `arr.length`. The walk still matters (the
/// operand's own sub-expressions get stamped), only the answer is ⊤.
fn descend_opaque(ctx: &RangeCtx, env: &mut Env, inner: &mut HirExpr, stamp: bool) -> Interval {
    eval(ctx, env, inner, stamp);
    Interval::top()
}

/// Abstractly evaluate `expr`, updating `env` for any embedded store and
/// (when `stamp`) eliding provably-in-bounds index checks. Returns the
/// expression's abstract value (⊤ when unmodelled).
pub(crate) fn eval(ctx: &RangeCtx, env: &mut Env, expr: &mut HirExpr, stamp: bool) -> Interval {
    // The value range of this expression's own result type, used to decide
    // whether a narrowing cast preserves its operand's range. Captured here
    // (an owned, Copy `Option`) so the `&mut expr.kind` match below can still
    // read it without a borrow conflict.
    let self_ty_range = int_type_range(&expr.ty);
    match &mut expr.kind {
        // Yields no value, so nothing bounds it — `top` is exact here rather
        // than conservative, since there is no value at all. The walk still
        // happens, which is what [`descend_opaque`] is for: this interpreter
        // threads `env` through every embedded write, and an unvisited subtree
        // would leave `env` describing a local the subtree had changed. That
        // the hint's address holds no write is `gather_prefetch`'s
        // `rematerialisable` whitelist talking, and a bounds-check elision
        // downstream is too expensive a thing to rest on another file's list.
        HirExprKind::Prefetch(inner) => descend_opaque(ctx, env, inner, stamp),
        HirExprKind::IntLiteral(n) => Interval::constant(*n),
        // A size or an offset in bytes. The value is the target's and is not
        // known here, but its sign is: no record is a negative number of
        // bytes long. Saying so lets a `buf[sizeof<T>() + i]` keep whatever
        // the rest of the expression proves instead of collapsing to `top`.
        HirExprKind::LayoutQuery(_) => Interval::range(0, axle_hir::POS_INF),
        HirExprKind::Local(id) => env_get(env, ctx, *id),
        // A parameter read carries its `nonneg_params` seed (see `param_range`).
        HirExprKind::Param(id) => ctx.param_range(*id),

        HirExprKind::Index(i) => {
            eval(ctx, env, &mut i.receiver, stamp);
            let idx_iv = eval(ctx, env, &mut i.idx, stamp);
            if stamp {
                maybe_elide(&i.receiver, idx_iv, i.len_source, &mut i.check);
            }
            Interval::top()
        }

        HirExprKind::ArithBinary(b) => {
            let l = eval(ctx, env, &mut b.lhs, stamp);
            let r = eval(ctx, env, &mut b.rhs, stamp);
            // Both operands proven `>= 0` ⇒ codegen may pick `udiv`/`urem`
            // (shorter than the signed magic sequence); one side is not enough
            // for value-equivalence.
            if stamp && matches!(b.op, ArithOp::Div | ArithOp::Mod) {
                let both_nonneg =
                    interval_proves_nonneg(l, SRC_RANGE) && interval_proves_nonneg(r, SRC_RANGE);
                let proven = both_nonneg.then_some((l, r));
                if proven.is_some() {
                    ctx.mark_nonneg(b.lhs.id, l);
                    ctx.mark_nonneg(b.rhs.id, r);
                }
                carry::div_operands(b, proven);
            }
            transfers::arith_binary(b.op, l, r, self_ty_range)
        }

        HirExprKind::BitBinary(b) => {
            let l = eval(ctx, env, &mut b.lhs, stamp);
            let r = eval(ctx, env, &mut b.rhs, stamp);
            transfers::bit_binary(b, l, r, self_ty_range)
        }

        HirExprKind::Unary(u) => {
            let v = eval(ctx, env, &mut u.operand, stamp);
            match u.op {
                // `-x` wraps at `INT_MIN` (`-INT_MIN == INT_MIN`), so confine
                // the negated interval to the result type.
                UnaryOp::Neg => fit_or_top(v.neg(), self_ty_range),
                UnaryOp::LogicalNot | UnaryOp::BitNot => Interval::top(),
            }
        }

        HirExprKind::Cast(c) => {
            let v = eval(ctx, env, &mut c.expr, stamp);
            match c.kind {
                // A widening keeps the integer value exactly.
                CastKind::IntWidening => v,
                // Past a checked narrowing the value is one the target holds:
                // every other value took the trap, which does not return. It
                // is also still whatever the operand was — the meet of the
                // two, not the target's window alone, or
                // `narrowChecked<i8>(x)` on an `x ∈ [0, 5]` would come back
                // `[-128, 127]` and lose the non-negativity the index passes
                // downstream are looking for.
                CastKind::CheckedIntNarrowing => match int_type_range(&c.to) {
                    Some(window) => v.meet(window),
                    None => v,
                },
                // A truncation keeps the value **iff** the operand's range
                // already fits the narrower target type (no bits are lost) —
                // e.g. `(seed % 20000) as i32` with `seed % 20000 ∈ [0,19999]`
                // stays `[0,19999]`. Otherwise the low bits are unpredictable
                // for range purposes, so fall to ⊤.
                //
                // That premise is also the witness codegen needs to emit the
                // truncation as `nsw`, so it is stamped here rather than
                // re-derived: the same interval, read once. It buys nothing at
                // the cast and everything at the *round trip* a narrow API
                // forces — `sext (trunc x)` folds to `x` only when flagged.
                CastKind::IntTruncation => {
                    if stamp {
                        carry::narrowing_fit(c, v, self_ty_range);
                    }
                    fit_or_top(v, self_ty_range)
                }
                // Every other cast (float, reinterpret, up/downcast,
                // enum-to-int, …) can change the integer value, so it is
                // unknown. A `_` (not an exhaustive list) is the sound default
                // here: any cast kind added later reads as ⊤, never a wrong
                // range.
                _ => Interval::top(),
            }
        }

        HirExprKind::Assign(a) => {
            let v = eval(ctx, env, &mut a.value, stamp);
            stamp_lvalue(ctx, env, &mut a.target, stamp);
            if let HirLValue::Local(id) = &a.target {
                env_set(env, ctx, *id, v);
            }
            v
        }

        HirExprKind::Compound(c) => {
            let rv = eval(ctx, env, &mut c.value, stamp);
            stamp_lvalue(ctx, env, &mut c.target, stamp);
            if let HirLValue::Local(id) = &c.target {
                let cur = env_get(env, ctx, *id);
                let next = match c.op {
                    CompoundOp::Arith(ArithOp::Add) => cur.add(rv),
                    CompoundOp::Arith(ArithOp::Sub) => cur.sub(rv),
                    _ => Interval::top(),
                };
                env_set(env, ctx, *id, next);
                // Read back the stored value: `env_set` confined it to the
                // local's width, so an inline `arr[d += C]` sees the wrap-safe
                // interval, not the raw math one.
                env_get(env, ctx, *id)
            } else {
                Interval::top()
            }
        }

        HirExprKind::IncDec(d) => {
            stamp_lvalue(ctx, env, &mut d.target, stamp);
            if let HirLValue::Local(id) = &d.target {
                let cur = env_get(env, ctx, *id);
                let one = Interval::constant(1);
                let next = match d.op {
                    IncDecOp::PreInc | IncDecOp::PostInc => cur.add(one),
                    IncDecOp::PreDec | IncDecOp::PostDec => cur.sub(one),
                };
                env_set(env, ctx, *id, next);
                // Post-inc/dec yields the OLD value (already width-confined by
                // the read that produced `cur`); pre-inc/dec yields the UPDATED
                // value, read back from the env so it carries `env_set`'s
                // two's-complement clamp — an `arr[++i]` never sees a raw
                // overflowed interval.
                match d.op {
                    IncDecOp::PreInc | IncDecOp::PreDec => env_get(env, ctx, *id),
                    IncDecOp::PostInc | IncDecOp::PostDec => cur,
                }
            } else {
                Interval::top()
            }
        }

        HirExprKind::Ternary(t) => {
            eval(ctx, env, &mut t.cond, stamp);
            let mut then_env = env.clone();
            let tv = eval(ctx, &mut then_env, &mut t.then_expr, stamp);
            let mut else_env = env.clone();
            let ev = eval(ctx, &mut else_env, &mut t.else_expr, stamp);
            *env = join_env(&then_env, &else_env);
            tv.join(ev)
        }

        HirExprKind::Match(m) => {
            eval(ctx, env, &mut m.scrutinee, stamp);
            let mut merged: Option<Env> = None;
            let mut val = Interval::empty();
            for arm in &mut m.arms {
                let mut ae = env.clone();
                if let Some(g) = &mut arm.guard {
                    eval(ctx, &mut ae, g, stamp);
                }
                val = val.join(eval(ctx, &mut ae, &mut arm.body, stamp));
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
            for arm in &mut m.arms {
                let mut ae = env.clone();
                eval(ctx, &mut ae, &mut arm.body, stamp);
            }
            Interval::top()
        }

        HirExprKind::NullCoalesce(nc) => {
            eval(ctx, env, &mut nc.lhs, stamp);
            let mut rhs_env = env.clone();
            eval(ctx, &mut rhs_env, &mut nc.rhs, stamp);
            *env = join_env(env, &rhs_env);
            Interval::top()
        }

        // Blocks in value position — thread the env through; block value ⊤.
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => {
            let out = exec_block(ctx, b, mem::take(env), stamp);
            *env = out;
            Interval::top()
        }

        // Containers: descend to reach nested index sites; value is ⊤.
        HirExprKind::Call(c) => {
            let int_args = carry::call_args(ctx, env, c, stamp);
            match c.target {
                HirCallTarget::Function(fid) => ctx.return_range(fid, &int_args),
                _ => Interval::top(),
            }
        }
        HirExprKind::StackAlloc(a) | HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => {
            for arg in &mut a.args {
                eval(ctx, env, arg, stamp);
            }
            Interval::top()
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &mut a.args {
                eval(ctx, env, arg, stamp);
            }
            Interval::top()
        }
        HirExprKind::MallocArray(m) => {
            let count = eval(ctx, env, &mut m.count, stamp);
            // The element count is a *role* a consumer asks about, like a
            // division operand or a call argument, and a role reaches
            // `nonneg_values` only if it is recorded here — an absent entry reads
            // as "unproven" to `malloc_check_downgrade`, never as "not asked".
            // The whole interval travels, not just the sign: discharging the
            // size-overflow trap needs the upper bound.
            if stamp && m.count.ty.is_integer() && interval_proves_nonneg(count, SRC_RANGE) {
                ctx.mark_nonneg(m.count.id, count);
            }
            Interval::top()
        }
        HirExprKind::ArrayRepeat { value, count, .. } => {
            eval(ctx, env, value, stamp);
            eval(ctx, env, count, stamp);
            Interval::top()
        }
        HirExprKind::HeapArrayInit { elements, .. } => {
            for e in elements {
                eval(ctx, env, e, stamp);
            }
            Interval::top()
        }
        HirExprKind::ArrayConcat { segments, .. } => {
            for seg in segments {
                match seg {
                    HirArraySegment::One(e) | HirArraySegment::Spread(e) => {
                        eval(ctx, env, e, stamp);
                    }
                }
            }
            Interval::top()
        }
        HirExprKind::StructInit(s) => {
            for f in &mut s.fields {
                eval(ctx, env, &mut f.value, stamp);
            }
            Interval::top()
        }
        HirExprKind::ArrayInit(v) | HirExprKind::TupleInit(v) => {
            for e in v {
                eval(ctx, env, e, stamp);
            }
            Interval::top()
        }
        HirExprKind::EnumCtor { payload, .. } => {
            for e in payload {
                eval(ctx, env, e, stamp);
            }
            Interval::top()
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                eval(ctx, env, p, stamp);
            }
            Interval::top()
        }
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
            eval(ctx, env, &mut f.receiver, stamp);
            Interval::top()
        }
        HirExprKind::TupleAccess { base, .. } => {
            eval(ctx, env, base, stamp);
            Interval::top()
        }
        HirExprKind::CmpBinary(b) => {
            eval(ctx, env, &mut b.lhs, stamp);
            eval(ctx, env, &mut b.rhs, stamp);
            Interval::top()
        }
        HirExprKind::LogicBinary(b) => {
            eval(ctx, env, &mut b.lhs, stamp);
            eval(ctx, env, &mut b.rhs, stamp);
            Interval::top()
        }
        HirExprKind::RangeBinary(r) => {
            eval(ctx, env, &mut r.lo, stamp);
            eval(ctx, env, &mut r.hi, stamp);
            Interval::top()
        }
        HirExprKind::ArrayLen(l) => descend_opaque(ctx, env, &mut l.receiver, stamp),
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner)
        | HirExprKind::Spawn(inner)
        | HirExprKind::TaskIsAlive(inner)
        | HirExprKind::FutureIsDone(inner) => descend_opaque(ctx, env, inner, stamp),
        HirExprKind::TryUnwrapShared(u) => descend_opaque(ctx, env, &mut u.inner, stamp),
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            descend_opaque(ctx, env, inner, stamp)
        }
        HirExprKind::TypeCheck(t) => descend_opaque(ctx, env, &mut t.expr, stamp),
        HirExprKind::Await(a) => descend_opaque(ctx, env, &mut a.future, stamp),
        HirExprKind::AwaitTimeout(at) => {
            eval(ctx, env, &mut at.future, stamp);
            eval(ctx, env, &mut at.millis, stamp);
            Interval::top()
        }
        HirExprKind::CoroCreate(cc) => {
            for a in &mut cc.args {
                eval(ctx, env, a, stamp);
            }
            Interval::top()
        }
        HirExprKind::JoinCreate(jc) => {
            eval(ctx, env, &mut jc.futures, stamp);
            Interval::top()
        }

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
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => Interval::top(),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArraySize, BitOp, BoundsCheckPolicy, FunctionId, HirArithBinary, HirLenSource,
        HirNodeId, HirType, IndexSignedness, LocalId, ScalarSignedness,
    };

    use axle_sema_kernel::interval;

    use super::*;
    use crate::hir_analyses::range::RangeCtx;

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
        eval(&ctx, &mut env, &mut e, true);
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

    /// Evaluate `arr[i]` on an `i32[8]` receiver with `i` bound to `idx`, and
    /// report the bounds policy the stamping pass left on the index site.
    fn index_check(idx: Interval) -> BoundsCheckPolicy {
        let ctx = ctx();
        let mut env = Env::new();
        env.set(LocalId::new(1), idx);
        let mut e = HirExpr::new(
            HirNodeId::new(20),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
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
                check: BoundsCheckPolicy::Checked,
                // The stamp lowering gives a static `i32[8]` receiver. The
                // pass reads it, so a fixture without one would exercise a
                // shape sema never produces.
                len_source: HirLenSource::Const(8),
                bytes: AccessBytes::default(),
            }),
        );
        eval(&ctx, &mut env, &mut e, true);
        let HirExprKind::Index(i) = &e.kind else {
            unreachable!("the fixture expression is an index");
        };
        i.check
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
        env.set(LocalId::new(0), Interval::range(0, interval::POS_INF));
        let mut e = node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Mod,
            lhs: Box::new(node(HirExprKind::Local(LocalId::new(0)))),
            rhs: Box::new(int_lit(20000)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }));
        let iv = eval(&ctx, &mut env, &mut e, false);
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
        let iv = eval(&ctx, &mut env, &mut e, false);
        assert!(!iv.fits_index(10));
    }

    /// Build a one-argument `Call` expression wrapping `arg`, so `eval`'s
    /// `Call` arm exercises the `nonneg_values` recording path under test.
    fn call_with_arg(arg: HirExpr) -> HirExpr {
        node(HirExprKind::Call(axle_hir::HirCallExpr {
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
            HirExprKind::BitBinary(axle_hir::HirBitBinary {
                signedness: Default::default(),
                op: BitOp::And,
                lhs: Box::new(node(HirExprKind::Local(LocalId::new(0)))),
                rhs: Box::new(int_lit(1023)),
            }),
        );
        let arg_id = arg.id;
        let mut call = call_with_arg(arg);
        eval(&ctx, &mut env, &mut call, true);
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
        env.set(LocalId::new(0), Interval::range(0, interval::POS_INF));
        let arg = node(HirExprKind::Local(LocalId::new(0)));
        let arg_id = arg.id;
        let mut call = call_with_arg(arg);
        eval(&ctx, &mut env, &mut call, true);
        assert_eq!(
            ctx.nonneg.borrow().get(&arg_id).copied(),
            Some(Interval::range(0, interval::POS_INF)),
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
        eval(&ctx, &mut env, &mut call, true);
        assert!(
            !ctx.nonneg.borrow().contains_key(&arg_id),
            "an unproven argument must not be recorded"
        );
    }
}
