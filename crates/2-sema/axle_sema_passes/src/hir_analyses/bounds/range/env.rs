//! Abstract environment for the value-range analysis — a per-program-point
//! map `LocalId → Interval`, the kernel's [`MapLattice`] over the interval
//! lattice.
//!
//! Entry/exit invariant: the map is **canonical** — an absent key means ⊤
//! (unknown), so ⊤-valued keys are never stored. That invariant is baked into
//! [`MapLattice`] (its `set` / `join` drop a ⊤ automatically), which is what
//! keeps map equality a sound fixpoint test and bounds the state. Every
//! operation here **over-approximates**: a local that is absent, or in the
//! alias-poisoned set, reads as ⊤ and therefore can never be proven in bounds —
//! its index stays `Checked`. The two range-specific concerns the kernel
//! lattice does not carry live here: the two's-complement store clamp
//! (`env_refine`) and the modulus / mask threshold widening (`widen_env`, the loop
//! termination guarantee).

use axle_hir_core::ids::{LocalId, ParamId};
use axle_interval::{Interval, POS_INF};

use axle_sema_kernel::dataflow::lattice::MapLattice;

use crate::hir_analyses::range::RangeCtx;

/// First key of the parameter slots in the environment. A parameter a guard
/// narrows needs an entry beside the locals, and the keys from here up cannot
/// meet a local's: a body does not declare two billion of them.
const PARAM_SLOT_BASE: u32 = 1 << 31;

/// First key of the range-end slots (`held_range`): above every key `param_slot`
/// hands out, which spans fewer than `1 << 30` parameters.
pub(super) const RANGE_SLOT_BASE: u32 = 3 << 30;

/// First key of the expression slots (`expression_facts`): above the range-end
/// slots, which a body fills from `RANGE_SLOT_BASE` two per range value.
pub(super) const EXPRESSION_SLOT_BASE: u32 = 7 << 29;

/// The environment key of parameter `id`, or `None` for an id with no room above
/// the base: two such ids would otherwise alias one key and one's narrowing would
/// answer for the other. A parameter with no key is read as its seed alone and
/// narrowed by no guard.
pub(crate) fn param_slot(id: ParamId) -> Option<LocalId> {
    PARAM_SLOT_BASE
        .checked_add(u32::from(id))
        .filter(|key| *key < RANGE_SLOT_BASE)
        .map(LocalId::new)
}

/// Read a parameter's interval: its entry seed (the declared window, or the
/// interprocedural premise) met with what the guards on the path narrowed it to.
///
/// A parameter the body writes reads its seed alone, whatever the environment
/// holds — the environment follows no store through a parameter.
pub(crate) fn param_get(env: &Env, ctx: &RangeCtx, id: ParamId) -> Interval {
    let seed = ctx.param_range(id);
    if ctx.writes_param(id) {
        return seed;
    }
    let Some(slot) = param_slot(id) else {
        return seed;
    };
    seed.meet(env_get(env, ctx, slot))
}

/// Per-program-point abstract state: each tracked local's proven interval,
/// over the kernel's canonical map lattice. An absent key is ⊤ (see the module
/// invariant), and the lattice never stores a ⊤ — that canonicality is what
/// makes the fixpoint's map equality test sound.
pub(crate) type Env = MapLattice<LocalId, Interval>;

/// Read a local's interval, honouring the poison set: an address-taken
/// (aliased) local is ⊤ because a store through the alias is invisible to
/// this value-blind pass. Off the poison path this is [`MapLattice::get`],
/// whose absent-key default is `Interval::top()`, met with the window the
/// local's type declares: every store into it was checked, so a join or a
/// widening that lost the stored interval did not lose the window.
pub(crate) fn env_get(env: &Env, ctx: &RangeCtx, id: LocalId) -> Interval {
    if ctx.is_poisoned(id) {
        return Interval::top();
    }
    let held = env.get(&id);
    match ctx.declared_window_of(id) {
        Some(window) => held.meet(window),
        None => held,
    }
}

/// Write a local's interval, then forget every expression that reads the local:
/// a write changes the value those entries were about.
pub(crate) fn env_set(env: &mut Env, ctx: &RangeCtx, id: LocalId, iv: Interval) {
    env_refine(env, ctx, id, iv);
    for slot in ctx.expression_facts.dependents_of(id) {
        env.set(*slot, Interval::top());
    }
}

/// Record an interval for a local while keeping the map canonical: a poisoned
/// local is never tracked, and a ⊤ value is the canonical "absent" so it is
/// removed rather than stored.
///
/// The stored interval is first **confined to the local's declared integer
/// width**. An Axle integer holds a two's-complement value, so a math-interval
/// that overflows the type (an accumulator widened to `[1, +∞)` stored in an
/// `i32`) is not a sound bound: the concrete value wraps and can be negative.
/// Only an interval that wholly fits the type survives, otherwise the value is
/// unknown and collapses to ⊤. This is the store-side twin of the
/// arithmetic-transfer clamp in `eval`, and it is what makes a later `x % C` /
/// `x & mask` on a stored local sound. A non-integer local is left unclamped.
///
/// A guard narrowing a local calls this door and not [`env_set`]: refining what
/// is known about a value leaves the expressions that read it exactly as proven.
pub(crate) fn env_refine(env: &mut Env, ctx: &RangeCtx, id: LocalId, iv: Interval) {
    let iv = match ctx.local_range(id) {
        Some(t) if iv.le(t) => iv,
        Some(_) => Interval::top(),
        None => iv,
    };
    // [`MapLattice::set`] drops a ⊤ value to the absent default on its own, so
    // both a clamp-to-⊤ and a poisoned local collapse to "unconstrained".
    let stored = if ctx.is_poisoned(id) {
        Interval::top()
    } else {
        iv
    };
    env.set(id, stored);
}

/// Lattice join of two environments (a control-flow merge). Delegates to
/// [`MapLattice::join`]: a key present in only one side has ⊤ on the other, so
/// its join is ⊤ and is dropped — only the intersection can carry a non-⊤
/// bound, and any pair that still joins to ⊤ is dropped too.
pub(crate) fn join_env(a: &Env, b: &Env) -> Env {
    a.join(b)
}

/// Widen every key carried at the loop head (`old`) against the post-join
/// state (`new`, which satisfies `new ⊒ old`). A key that appears solely in
/// `new` widens to ⊤ and is dropped — loop-body-local bindings do not need
/// to be loop-carried, they are recomputed during the body pass.
///
/// This is [`MapLattice::widen`]'s pointwise structure with a range-specific
/// per-key operator: [`widen_interval`] applies the modulus / mask threshold
/// ladder and the non-negative `lo = 0` clamp, neither of which the kernel's
/// default `Interval::widen` (plain ∓∞ widening) performs. The map storage and
/// the canonical ⊤-drop come from the lattice ([`MapLattice::set`]); the
/// widening operator stays here where the threshold ladder lives.
pub(crate) fn widen_env(old: &Env, new: &Env, thresholds: &[i128]) -> Env {
    let mut out = Env::new();
    for (k, ov) in old.iter() {
        let widened = widen_interval(*ov, new.get(k), thresholds);
        out.set(*k, widened);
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
/// of that, the result is clamped back up to `[0, +∞)` when the post-join value
/// is non-negative, which preserves the `lo = 0` of a non-negative induction.
/// It stays a sound widening (the result ⊒ both inputs) and still terminates:
/// each endpoint climbs a finite ladder (`{concrete} ∪ thresholds ∪ {∓∞}`)
/// monotonically, so the ascending chain stabilises.
///
/// The clamp is a **proof**-strengthened step, not a lattice reading:
/// [`Interval::is_nonneg`] is vacuously true on ⊥, and clamping there would
/// raise `lo` above the input's — a widening that shrinks.
pub(crate) fn widen_interval(old: Interval, new: Interval, thresholds: &[i128]) -> Interval {
    let base = old.widen_thresholds(new, thresholds);
    if new.proves_nonneg() {
        base.meet(Interval::range(0, POS_INF))
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use axle_hir_core::ty::HirType;
    use axle_interval::{Interval, NEG_INF};

    use axle_sema_facts::int::ty_range;

    use super::*;

    fn empty_ctx() -> RangeCtx {
        RangeCtx::for_test(Default::default())
    }

    #[test]
    fn test_param_slot_id_without_room_has_no_key() {
        assert_eq!(
            param_slot(ParamId::new(3)),
            Some(LocalId::new(PARAM_SLOT_BASE + 3))
        );
        assert_eq!(param_slot(ParamId::new(u32::MAX)), None);
        assert_eq!(
            param_slot(ParamId::new(RANGE_SLOT_BASE - PARAM_SLOT_BASE)),
            None
        );
    }

    #[test]
    fn test_widen_interval_keeps_nonneg_lower_bound_at_zero() {
        // [12345,12345] then joined to [0, M-1]: the classic LCG shape. The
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

    /// A join that yields ⊥ leaves the input untouched. `is_nonneg` is
    /// vacuously true on ⊥, so a clamp keyed on it fires here and lifts `lo`
    /// above the range it is supposed to widen.
    #[test]
    fn test_widen_interval_bottom_input_keeps_the_widened_range() {
        let old = Interval::range(-5, 7);
        assert_eq!(widen_interval(old, Interval::Empty, &[]), old);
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
        assert_eq!(j.get(&LocalId::new(0)), Interval::range(0, 9));
        assert_eq!(j.get(&LocalId::new(1)), Interval::top());
    }

    #[test]
    fn test_env_set_top_removes_key() {
        let ctx = empty_ctx();
        let mut e = Env::new();
        env_set(&mut e, &ctx, LocalId::new(0), Interval::range(0, 5));
        assert_eq!(e.get(&LocalId::new(0)), Interval::range(0, 5));
        env_set(&mut e, &ctx, LocalId::new(0), Interval::top());
        assert_eq!(e.get(&LocalId::new(0)), Interval::top());
        assert!(e.is_empty());
    }

    #[test]
    fn test_env_get_poisoned_local_is_top() {
        let mut poisoned = HashSet::new();
        poisoned.insert(LocalId::new(7));
        let ctx = RangeCtx::for_test(poisoned);
        let mut e = Env::new();
        // Even a stored value is masked by the poison set.
        e.set(LocalId::new(7), Interval::range(0, 1));
        assert_eq!(env_get(&e, &ctx, LocalId::new(7)), Interval::top());
    }

    /// A ctx where local `id` is declared with `ty`'s integer width — the
    /// input `env_refine`'s store clamp reads.
    fn ctx_with_local_ty(id: u32, ty: HirType) -> RangeCtx {
        let mut ranges = HashMap::new();
        if let Some(iv) = ty_range::int_type_range(&ty) {
            ranges.insert(LocalId::new(id), iv);
        }
        RangeCtx {
            local_ranges: ranges,
            ..RangeCtx::for_test(HashSet::new())
        }
    }

    /// The store clamp's rejecting direction: `[1, +inf)` — the shape a
    /// widened accumulator takes — is not a sound bound for an `i32`, whose
    /// concrete value wraps negative. It must collapse to ⊤ (an absent key),
    /// or a later `acc % 16` inherits a positive range it does not have and
    /// its index check is wrongly elided (an OOB write).
    #[test]
    fn test_env_set_interval_overflowing_declared_i32_is_dropped() {
        let ctx = ctx_with_local_ty(0, HirType::I32);
        let mut e = Env::new();
        env_set(&mut e, &ctx, LocalId::new(0), Interval::range(1, POS_INF));
        assert_eq!(e.get(&LocalId::new(0)), Interval::top());
    }

    /// The accepting direction: an interval wholly inside the declared width
    /// cannot wrap, so it survives verbatim. Without this the clamp could be
    /// "fixed" into dropping every store and silently disabling the analysis.
    #[test]
    fn test_env_set_interval_fitting_declared_i32_is_stored() {
        let ctx = ctx_with_local_ty(0, HirType::I32);
        let mut e = Env::new();
        env_set(&mut e, &ctx, LocalId::new(0), Interval::range(0, 100));
        assert_eq!(e.get(&LocalId::new(0)), Interval::range(0, 100));
    }

    /// The exact frontier: `[0, i32::MAX]` is representable, so it is kept.
    #[test]
    fn test_env_set_interval_touching_i32_max_is_stored() {
        let ctx = ctx_with_local_ty(0, HirType::I32);
        let mut e = Env::new();
        let iv = Interval::range(0, i32::MAX as i128);
        env_set(&mut e, &ctx, LocalId::new(0), iv);
        assert_eq!(e.get(&LocalId::new(0)), iv);
    }

    /// One value past the frontier: `[0, i32::MAX + 1]` is not, so it is ⊤.
    /// The pair with the test above pins the clamp to `<=`, not `<`.
    #[test]
    fn test_env_set_interval_one_past_i32_max_is_dropped() {
        let ctx = ctx_with_local_ty(0, HirType::I32);
        let mut e = Env::new();
        env_set(
            &mut e,
            &ctx,
            LocalId::new(0),
            Interval::range(0, i32::MAX as i128 + 1),
        );
        assert_eq!(e.get(&LocalId::new(0)), Interval::top());
    }

    /// The same interval that a declared `i32` rejects is kept for a declared
    /// `i64` — the clamp is per-local-width, not a global cap.
    #[test]
    fn test_env_set_i32_overflowing_interval_fits_an_i64_local() {
        let ctx = ctx_with_local_ty(0, HirType::I64);
        let mut e = Env::new();
        let iv = Interval::range(0, i32::MAX as i128 + 1);
        env_set(&mut e, &ctx, LocalId::new(0), iv);
        assert_eq!(e.get(&LocalId::new(0)), iv);
    }

    /// A local with no registered integer range (a non-integer, or a local the
    /// function never declared) is left unclamped — the documented `None`
    /// branch. Pinned so a future change to "unknown width ⇒ drop" is a
    /// deliberate decision, not an accident.
    #[test]
    fn test_env_set_local_without_declared_range_is_unclamped() {
        let ctx = RangeCtx::for_test(HashSet::new());
        let mut e = Env::new();
        let iv = Interval::range(1, POS_INF);
        env_set(&mut e, &ctx, LocalId::new(0), iv);
        assert_eq!(e.get(&LocalId::new(0)), iv);
    }

    /// A poisoned local is never tracked even when the value would fit: the
    /// alias channel makes any stored bound unsound.
    #[test]
    fn test_env_set_poisoned_local_is_never_stored() {
        let mut poisoned = HashSet::new();
        poisoned.insert(LocalId::new(0));
        let ctx = RangeCtx::for_test(poisoned);
        let mut e = Env::new();
        env_set(&mut e, &ctx, LocalId::new(0), Interval::range(0, 5));
        assert_eq!(e.get(&LocalId::new(0)), Interval::top());
    }

    #[test]
    fn test_env_get_absent_key_is_top() {
        assert_eq!(
            env_get(&Env::new(), &empty_ctx(), LocalId::new(0)),
            Interval::top()
        );
    }

    /// Two environments sharing no key join to the empty (all-⊤) map — the
    /// canonical form the fixpoint's equality test depends on.
    #[test]
    fn test_join_env_disjoint_keys_yields_empty_map() {
        let ctx = empty_ctx();
        let mut a = Env::new();
        let mut b = Env::new();
        env_set(&mut a, &ctx, LocalId::new(0), Interval::range(0, 5));
        env_set(&mut b, &ctx, LocalId::new(1), Interval::range(0, 5));
        assert!(join_env(&a, &b).is_empty());
    }

    /// A key whose two sides join to ⊤ is dropped rather than stored as ⊤ —
    /// storing it would break the canonical-map invariant and make the
    /// fixpoint's `widened == head` test compare non-equal maps forever.
    #[test]
    fn test_join_env_top_join_drops_the_key() {
        let ctx = empty_ctx();
        let mut a = Env::new();
        let mut b = Env::new();
        a.set(LocalId::new(0), Interval::range(NEG_INF, 0));
        env_set(&mut b, &ctx, LocalId::new(0), Interval::range(0, POS_INF));
        assert!(join_env(&a, &b).is_empty());
    }

    /// The widening's threshold ladder: a hi end moving outward snaps to the
    /// tightest covering landmark (`1023`, a `& 1023` mask) instead of jumping
    /// to +∞. That is what keeps a masked loop-carried value bounded across the
    /// fixpoint — without it the bound is lost and every index stays checked.
    #[test]
    fn test_widen_interval_snaps_hi_to_the_covering_threshold() {
        let w = widen_interval(Interval::range(0, 10), Interval::range(0, 20), &[1023]);
        assert_eq!(w, Interval::range(0, 1023));
    }

    /// The ladder's other direction: no threshold covers the moved endpoint, so
    /// the hi falls to +∞. The bound is lost — sound, just unoptimised.
    #[test]
    fn test_widen_interval_uncovered_hi_falls_to_infinity() {
        let w = widen_interval(Interval::range(0, 10), Interval::range(0, 5000), &[1023]);
        assert_eq!(w, Interval::range(0, POS_INF));
    }

    /// A stable endpoint does not widen at all: widening only ever fires on an
    /// endpoint that actually moved outward.
    #[test]
    fn test_widen_interval_stable_interval_is_unchanged() {
        let iv = Interval::range(0, 10);
        assert_eq!(widen_interval(iv, iv, &[1023]), iv);
    }

    /// `widen_env` drops a key carried at the head whose widened value is ⊤ —
    /// again the canonical-map invariant, and the reason a loop that loses a
    /// bound converges instead of oscillating.
    #[test]
    fn test_widen_env_key_widening_to_top_is_dropped() {
        let ctx = empty_ctx();
        let mut old = Env::new();
        let mut new = Env::new();
        env_set(&mut old, &ctx, LocalId::new(0), Interval::range(0, 10));
        // The new value moved outward on both ends with no threshold to snap
        // to, and is not provably non-negative → ⊤.
        env_set(&mut new, &ctx, LocalId::new(0), Interval::range(-5, 5000));
        assert!(widen_env(&old, &new, &[]).is_empty());
    }

    /// A key present only in `new` is loop-body-local, not loop-carried: it is
    /// not widened into the head.
    #[test]
    fn test_widen_env_key_absent_from_old_is_not_carried() {
        let ctx = empty_ctx();
        let mut new = Env::new();
        env_set(&mut new, &ctx, LocalId::new(1), Interval::range(0, 3));
        assert!(widen_env(&Env::new(), &new, &[]).is_empty());
    }

    /// Pins `join_env` and `widen_env` to pointwise semantics on a two-key
    /// environment. `join` hulls the shared key and
    /// drops the one-sided one to ⊤; `widen` threshold-widens each of `old`'s
    /// keys against `new` (⊤ when absent), keeping the non-negative `lo = 0`
    /// and dropping a key that widens to ⊤. A drift here is a wrong bound, so a
    /// wrongly-elided guard.
    #[test]
    fn test_join_and_widen_match_pointwise_semantics_on_two_keys() {
        let ctx = empty_ctx();
        let k0 = LocalId::new(0);
        let k1 = LocalId::new(1);

        let mut a = Env::new();
        let mut b = Env::new();
        env_set(&mut a, &ctx, k0, Interval::range(0, 10));
        env_set(&mut a, &ctx, k1, Interval::range(0, 3));
        env_set(&mut b, &ctx, k0, Interval::range(5, 20));
        // k1 is present only in `a`.

        // Join: the shared key is the convex hull `[0,10] ⊔ [5,20] = [0,20]`;
        // the one-sided k1 joins against ⊤ and is dropped.
        let j = join_env(&a, &b);
        assert_eq!(j.get(&k0), Interval::range(0, 20));
        assert_eq!(j.get(&k1), Interval::top());
        assert_eq!(j.len(), 1);

        // Widen(old = a, new = j) with no thresholds: k0's hi moves `10 → 20`
        // with no landmark to snap to, so it climbs to `+∞`, but the
        // non-negative clamp holds `lo = 0` → `[0, +∞)`. k1's new value is ⊤,
        // so it widens to ⊤ and is dropped.
        let w = widen_env(&a, &j, &[]);
        assert_eq!(w.get(&k0), Interval::range(0, POS_INF));
        assert_eq!(w.get(&k1), Interval::top());
        assert_eq!(w.len(), 1);
    }
}
