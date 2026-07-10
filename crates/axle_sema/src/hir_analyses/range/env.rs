//! Abstract environment for the value-range analysis — a per-program-point
//! map `LocalId → Interval` over the kernel's interval lattice.
//!
//! Entry/exit invariant: the map is **canonical** — an absent key means ⊤
//! (unknown), so ⊤-valued keys are never stored. That keeps map equality a
//! sound fixpoint test and bounds the state. Every operation here
//! **over-approximates**: a local that is absent, or in the alias-poisoned
//! set, reads as ⊤ and therefore can never be proven in bounds — its index
//! stays `Checked`. The join, the 0-threshold widening (the loop
//! termination guarantee), and the receiver static-length lookup codegen
//! mirrors all live here.

use axle_hir::{HirExpr, HirExprKind, LocalId};
use axle_sema_kernel::interval::{Interval, POS_INF};
use std::collections::HashMap;

/// Per-program-point abstract state: each tracked local's proven interval.
/// An absent key is ⊤ (see the module invariant).
pub(crate) type Env = HashMap<LocalId, Interval>;

/// Read a local's interval, honouring the poison set: an address-taken
/// (aliased) local is ⊤ because a store through the alias is invisible to
/// this value-blind pass.
pub(crate) fn env_get(
    env: &Env,
    ctx: &crate::hir_analyses::range::RangeCtx,
    id: LocalId,
) -> Interval {
    if ctx.is_poisoned(id) {
        return Interval::top();
    }
    env.get(&id).copied().unwrap_or_else(Interval::top)
}

/// Write a local's interval, keeping the map canonical: a poisoned local is
/// never tracked, and a ⊤ value is the canonical "absent" so it is removed
/// rather than stored.
///
/// The stored interval is first **confined to the local's declared integer
/// width**. An Axle integer holds a two's-complement value, so a math-interval
/// that overflows the type (e.g. an accumulator widened to `[1, +∞)` stored in
/// an `i32`) is not a sound bound — the concrete value wraps and can be
/// negative. Only an interval that wholly fits the type survives; otherwise the
/// value is unknown and collapses to ⊤. This is the store-side twin of the
/// arithmetic-transfer clamp in `eval`, and it is what makes a later `x % C` /
/// `x & mask` on a stored local sound. A non-integer local (no range) is left
/// unclamped.
pub(crate) fn env_set(
    env: &mut Env,
    ctx: &crate::hir_analyses::range::RangeCtx,
    id: LocalId,
    iv: Interval,
) {
    let iv = match ctx.local_range(id) {
        Some(t) if iv.le(t) => iv,
        Some(_) => Interval::top(),
        None => iv,
    };
    if ctx.is_poisoned(id) || iv == Interval::top() {
        env.remove(&id);
    } else {
        env.insert(id, iv);
    }
}

/// Lattice join of two environments (a control-flow merge). A key present
/// in only one side has ⊤ on the other, so its join is ⊤ and is dropped —
/// only the intersection can carry a non-⊤ bound.
pub(crate) fn join_env(a: &Env, b: &Env) -> Env {
    let mut out = Env::new();
    for (k, va) in a {
        if let Some(vb) = b.get(k) {
            let j = va.join(*vb);
            if j != Interval::top() {
                out.insert(*k, j);
            }
        }
    }
    out
}

/// Widen every key carried at the loop head (`old`) against the post-join
/// state (`new`, which satisfies `new ⊒ old`). A key that appears solely in
/// `new` widens to ⊤ and is dropped — loop-body-local bindings do not need
/// to be loop-carried, they are recomputed during the body pass.
pub(crate) fn widen_env(old: &Env, new: &Env, thresholds: &[i128]) -> Env {
    let mut out = Env::new();
    for (k, ov) in old {
        let nv = new.get(k).copied().unwrap_or_else(Interval::top);
        let w = widen_interval(*ov, nv, thresholds);
        if w != Interval::top() {
            out.insert(*k, w);
        }
    }
    out
}

/// Interval widening with the modulus / mask `thresholds` ladder plus `0` on
/// the low end.
///
/// The kernel `widen_thresholds` snaps an outward-moving endpoint to the
/// tightest covering threshold (a `% C` landmark `C-1`, an `& mask`) instead
/// of jumping to ∓∞ — that is what keeps the `hi = M-1` of an LCG
/// `seed = (seed*A) % M` alive across the fixpoint (without it, `seed` widens
/// to `[0, +∞)` and `seed*A` can no longer be proven non-overflowing). On top
/// of that, clamping the widened result back up to `[0, +∞)` **when the
/// post-join value is non-negative** preserves the `lo = 0` of a non-negative
/// induction. It stays a sound widening (the result ⊒ both inputs) and still
/// terminates: each endpoint climbs a finite ladder (`{concrete} ∪ thresholds ∪
/// {∓∞}`) monotonically, so the ascending chain stabilises.
pub(crate) fn widen_interval(old: Interval, new: Interval, thresholds: &[i128]) -> Interval {
    let base = old.widen_thresholds(new, thresholds);
    if new.is_nonneg() {
        base.meet(Interval::range(0, POS_INF))
    } else {
        base
    }
}

/// The compile-time element count codegen uses as the bounds length for
/// `receiver`, or `None` when it has no statically-known count.
///
/// Mirrors codegen's `compute_index_gep` length source exactly —
/// `direct_array.and_then(static_array_len).or(static_buf_count)`: the
/// static-array element count of the (pointer-peeled) receiver type first,
/// then a `Local` receiver's `static_buf_count` (a `T[N]` / `malloc<T>(N)`
/// const-count buffer). Reading the identical source is what makes an
/// elision sound — proving `idx < N` here bounds the exact `N` codegen
/// builds the `inbounds` GEP against, so the trap can be dropped.
pub(crate) fn receiver_static_len(
    ctx: &crate::hir_analyses::range::RangeCtx,
    receiver: &HirExpr,
) -> Option<u64> {
    receiver
        .ty
        .peel_array()
        .filter(|t| t.is_static_array())
        .and_then(|t| t.static_array_len())
        .or_else(|| match &receiver.kind {
            HirExprKind::Local(id) => ctx.buf_count(*id),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_analyses::range::RangeCtx;
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirType};
    use axle_sema_kernel::interval::Interval;

    fn empty_ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default(), Default::default())
    }

    #[test]
    fn test_widen_interval_keeps_nonneg_lower_bound_at_zero() {
        // [12345,12345] then join'd to [0, M-1]: the classic LCG shape. The
        // low end moved down to 0 and the high end up — plain kernel
        // widening would send lo to −∞, but the 0-threshold keeps lo = 0,
        // proving the value stays non-negative.
        let old = Interval::constant(12345);
        let new = old.join(Interval::range(0, 32767));
        let w = widen_interval(old, new, &[]);
        assert!(
            w.is_nonneg(),
            "widened value must stay provably non-negative"
        );
    }

    #[test]
    fn test_widen_interval_signed_value_falls_to_infinity() {
        // A value that can be negative must NOT be clamped to non-negative:
        // the low end is allowed to reach −∞ (conservative, sound).
        let old = Interval::constant(5);
        let new = old.join(Interval::range(-3, 9));
        let w = widen_interval(old, new, &[]);
        assert!(!w.is_nonneg());
    }

    #[test]
    fn test_join_env_keeps_only_intersection() {
        let ctx = empty_ctx();
        let mut a = Env::new();
        let mut b = Env::new();
        env_set(&mut a, &ctx, LocalId::new(0), Interval::range(0, 5));
        env_set(&mut a, &ctx, LocalId::new(1), Interval::range(0, 3));
        env_set(&mut b, &ctx, LocalId::new(0), Interval::range(2, 9));
        let j = join_env(&a, &b);
        // Key 0 is in both → joined; key 1 only in `a` → ⊤ → dropped.
        assert_eq!(j.get(&LocalId::new(0)), Some(&Interval::range(0, 9)));
        assert!(!j.contains_key(&LocalId::new(1)));
    }

    #[test]
    fn test_env_set_top_removes_key() {
        let ctx = empty_ctx();
        let mut e = Env::new();
        env_set(&mut e, &ctx, LocalId::new(0), Interval::range(0, 5));
        assert!(e.contains_key(&LocalId::new(0)));
        env_set(&mut e, &ctx, LocalId::new(0), Interval::top());
        assert!(!e.contains_key(&LocalId::new(0)));
    }

    #[test]
    fn test_env_get_poisoned_local_is_top() {
        let mut poisoned = std::collections::HashSet::new();
        poisoned.insert(LocalId::new(7));
        let ctx = RangeCtx::for_test(poisoned, Default::default());
        let mut e = Env::new();
        // Even a stored value is masked by the poison set.
        e.insert(LocalId::new(7), Interval::range(0, 1));
        assert_eq!(env_get(&e, &ctx, LocalId::new(7)), Interval::top());
    }

    fn arr_static(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: axle_hir::ArraySize::Static(n),
        }
    }

    #[test]
    fn test_receiver_static_len_from_static_array_type() {
        let ctx = empty_ctx();
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_static(16),
            HirExprKind::Local(LocalId::new(0)),
        );
        assert_eq!(receiver_static_len(&ctx, &recv), Some(16));
    }

    #[test]
    fn test_receiver_static_len_from_local_buf_count() {
        // A `HeapOwned<i32>` local carrying `static_buf_count = 20000`
        // (a `T[N]` / `malloc<T>(N)` buffer) — the length codegen reads
        // off the binding, not the type.
        let mut counts = HashMap::new();
        counts.insert(LocalId::new(3), 20000u64);
        let ctx = RangeCtx::for_test(Default::default(), counts);
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(3)),
        );
        assert_eq!(receiver_static_len(&ctx, &recv), Some(20000));
    }

    #[test]
    fn test_receiver_static_len_dynamic_array_is_none() {
        // A dynamic `T[]` receiver has no compile-time length → never
        // elided by this pass.
        let ctx = empty_ctx();
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir::ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(0)),
        );
        assert_eq!(receiver_static_len(&ctx, &recv), None);
    }
}
