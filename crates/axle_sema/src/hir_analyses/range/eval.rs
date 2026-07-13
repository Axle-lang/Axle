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

use crate::hir_analyses::range::env::{env_get, env_set, join_env, receiver_static_len, Env};
use crate::hir_analyses::range::interp::exec_block;
use crate::hir_analyses::range::RangeCtx;
use axle_hir::{
    ArithOp, BitOp, BoundsCheckPolicy, CastKind, CompoundOp, HirExpr, HirExprKind, HirLValue,
    HirType, IncDecOp, UnaryOp,
};
use axle_sema_kernel::interval::Interval;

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
        HirExprKind::IntLiteral(n) => Interval::constant(*n as i128),
        HirExprKind::Local(id) => env_get(env, ctx, *id),

        HirExprKind::Index(i) => {
            eval(ctx, env, &mut i.receiver, stamp);
            let idx_iv = eval(ctx, env, &mut i.idx, stamp);
            if stamp {
                maybe_elide(ctx, &i.receiver, idx_iv, &mut i.check);
            }
            Interval::top()
        }

        HirExprKind::ArithBinary(b) => {
            let l = eval(ctx, env, &mut b.lhs, stamp);
            let r = eval(ctx, env, &mut b.rhs, stamp);
            match b.op {
                // `+ - *` wrap in two's complement, so the math interval is a
                // sound value bound only when it wholly fits the result type.
                ArithOp::Add => fit_or_top(l.add(r), self_ty_range),
                ArithOp::Sub => fit_or_top(l.sub(r), self_ty_range),
                ArithOp::Mul => fit_or_top(l.mul(r), self_ty_range),
                // `x % C` with a literal modulus: the remainder magnitude is
                // `< |C|`, which fits the operand type (C is a typed literal),
                // so it never wraps — non-negative when `x` is.
                ArithOp::Mod => match b.rhs.as_int_literal() {
                    Some(c) => l.rem_const(c as i128),
                    None => Interval::top(),
                },
                ArithOp::Div => Interval::top(),
            }
        }

        HirExprKind::BitBinary(b) => {
            let l = eval(ctx, env, &mut b.lhs, stamp);
            let r = eval(ctx, env, &mut b.rhs, stamp);
            match b.op {
                // `x & maskLit` / `maskLit & x`: a non-negative constant
                // mask bounds the result to `[0, mask]`.
                BitOp::And => {
                    if let Some(m) = b.rhs.as_int_literal() {
                        l.and_mask(m as i128)
                    } else if let Some(m) = b.lhs.as_int_literal() {
                        r.and_mask(m as i128)
                    } else {
                        Interval::top()
                    }
                }
                // `x << k` is `x * 2^k`, which wraps: bound it only when the
                // shifted interval still fits the result type.
                BitOp::Shl => match b.rhs.as_int_literal() {
                    Some(k) if (0..127).contains(&k) => {
                        fit_or_top(l.shl_const(k as u32), self_ty_range)
                    }
                    _ => Interval::top(),
                },
                BitOp::Or | BitOp::Xor | BitOp::Shr | BitOp::Ushr => Interval::top(),
            }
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
                // A truncation keeps the value **iff** the operand's range
                // already fits the narrower target type (no bits are lost) —
                // e.g. `(seed % 20000) as i32` with `seed % 20000 ∈ [0,19999]`
                // stays `[0,19999]`. Otherwise the low bits are unpredictable
                // for range purposes, so fall to ⊤.
                CastKind::IntTruncation => fit_or_top(v, self_ty_range),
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
            let out = exec_block(ctx, b, std::mem::take(env), stamp);
            *env = out;
            Interval::top()
        }

        // Containers: descend to reach nested index sites; value is ⊤.
        HirExprKind::Call(c) => {
            for a in &mut c.args {
                eval(ctx, env, a, stamp);
            }
            Interval::top()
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
            eval(ctx, env, &mut m.count, stamp);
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
        HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::ArrayLen(inner)
        | HirExprKind::ShareOwned(inner)
        | HirExprKind::TryUnwrapShared(inner)
        | HirExprKind::Downgrade(inner)
        | HirExprKind::UpgradeWeak(inner)
        | HirExprKind::WeakDec(inner)
        | HirExprKind::Spawn(inner)
        | HirExprKind::TaskIsAlive(inner)
        | HirExprKind::FutureIsDone(inner) => {
            eval(ctx, env, inner, stamp);
            Interval::top()
        }
        HirExprKind::RefcountInc { inner, .. } | HirExprKind::RefcountDec { inner, .. } => {
            eval(ctx, env, inner, stamp);
            Interval::top()
        }
        HirExprKind::TypeCheck(t) => {
            eval(ctx, env, &mut t.expr, stamp);
            Interval::top()
        }
        HirExprKind::Await(a) => {
            eval(ctx, env, &mut a.future, stamp);
            Interval::top()
        }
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

        // True leaves with no sub-expression and no integer bound to
        // contribute: everything unknown ⇒ ⊤.
        HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Param(_)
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

/// Confine an arithmetic transfer result to the operand's declared integer
/// width. Axle integer `+ - * << unary-` **wrap** in two's complement (codegen
/// emits the `add` / `mul` with no `nsw`), so a math-interval that overflows
/// the result type is not a sound value bound: the wrapped value can land
/// anywhere, negatives included. The interval is exact only when it wholly fits
/// the type (no wrap is then possible); otherwise the value is unknown ⇒ ⊤.
/// `ty_range == None` (non-integer / unknown width) is likewise ⊤. This is the
/// same discipline the narrowing cast applies — the one place it already lived.
fn fit_or_top(v: Interval, ty_range: Option<Interval>) -> Interval {
    match ty_range {
        Some(t) if v.le(t) => v,
        _ => Interval::top(),
    }
}

/// The value range of an integer scalar type — used to decide whether a
/// narrowing cast preserves its operand's range (no bits lost iff the
/// operand already fits the target). `None` for non-integer / unknown-width
/// types, which keeps the caller at ⊤.
pub(crate) fn int_type_range(ty: &HirType) -> Option<Interval> {
    let (lo, hi) = match ty {
        HirType::I8 => (i8::MIN as i128, i8::MAX as i128),
        HirType::I16 => (i16::MIN as i128, i16::MAX as i128),
        HirType::I32 => (i32::MIN as i128, i32::MAX as i128),
        HirType::I64 => (i64::MIN as i128, i64::MAX as i128),
        _ => return None,
    };
    Some(Interval::range(lo, hi))
}

/// Descend an assignment target: stamp nested index write sites and apply
/// any embedded write in a `Field` / `Index` / `Deref` receiver path.
pub(crate) fn stamp_lvalue(ctx: &RangeCtx, env: &mut Env, lv: &mut HirLValue, stamp: bool) {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        HirLValue::Field { receiver, .. } => {
            eval(ctx, env, receiver, stamp);
        }
        HirLValue::Index {
            receiver,
            idx,
            check,
            ..
        } => {
            eval(ctx, env, receiver, stamp);
            let idx_iv = eval(ctx, env, idx, stamp);
            if stamp {
                maybe_elide(ctx, receiver, idx_iv, check);
            }
        }
        HirLValue::Deref(inner) => {
            eval(ctx, env, inner, stamp);
        }
    }
}

/// Elide the bounds check when `idx` is provably contained in `[0, N)` of
/// the receiver's static length `N`. Only ever writes `Elided` (never
/// `Checked`) — a missed proof leaves the conservative default in place.
fn maybe_elide(ctx: &RangeCtx, receiver: &HirExpr, idx: Interval, check: &mut BoundsCheckPolicy) {
    if let Some(n) = receiver_static_len(ctx, receiver) {
        if idx.fits_index(n as i128) {
            *check = BoundsCheckPolicy::Elided;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_analyses::range::RangeCtx;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirType, LocalId, ScalarSignedness};

    fn ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default(), Default::default())
    }

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn int_lit(n: i64) -> HirExpr {
        node(HirExprKind::IntLiteral(n))
    }

    #[test]
    fn test_eval_mod_of_nonneg_local_is_bounded_nonneg() {
        // With `seed` proven `[0, +inf)`, `seed % 20000` is `[0, 19999]`.
        let ctx = ctx();
        let mut env = Env::new();
        env.insert(
            LocalId::new(0),
            Interval::range(0, axle_sema_kernel::interval::POS_INF),
        );
        let mut e = node(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Mod,
            lhs: Box::new(node(HirExprKind::Local(LocalId::new(0)))),
            rhs: Box::new(int_lit(20000)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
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
}
