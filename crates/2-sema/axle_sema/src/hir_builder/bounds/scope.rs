//! The flow-sensitive state the bounds check reads: per-local integer
//! ranges and symbolic length bounds, held on a frame stack.
//!
//! [`BoundsScope`] pairs two [`ScopeStack`] frames that move in lockstep:
//! - `scope` — a numeric [`IntRange`] per local (`if (i < N)` narrowing,
//!   `for-of` induction pinning). Proves `lo <= i < hi` for constant `N`.
//! - `len_bound` — an index local's symbolic upper bound, a [`LenKey`]
//!   naming the array whose `.length` bounds it. Proves `i < length(place)`
//!   when the upper bound is a runtime length, which a numeric range cannot
//!   express.
//!
//! Both frames are pushed on `if` / loop entry and popped on exit, so a
//! narrowing never leaks to a sibling or parent scope. Reassignment /
//! address-of invalidation clears the stale facts (see the `invalidate_*`
//! methods); [`super::check_index_access`] reads them to pick the policy.

use axle_hir::{HirExpr, HirExprKind, LocalId};
use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};
use axle_sema_kernel::scope::ScopeStack;

/// Identity of an array *place* whose `.length` bounds an index — the
/// symbolic upper bound a numeric [`IntRange`] cannot express. Two
/// occurrences of the same place (the `arr` in `0..arr.length` and the
/// `arr` in `arr[i]`) map to the same key, which is how the elision proof
/// links an index's proven upper bound to the array it indexes.
///
/// Only bindings whose length is stable between the proof and the access
/// are representable: a plain `Local` / `Param`. A field / index / call
/// receiver yields `None` (no symbolic bound → the access stays guarded),
/// because proving its length loop-invariant needs alias reasoning this
/// pass does not attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LenKey {
    Local(u32),
    Param(u32),
}

/// The [`LenKey`] of an array-valued place expression, or `None` when the
/// place is not a bare binding (see [`LenKey`]).
pub(crate) fn len_key_of(expr: &HirExpr) -> Option<LenKey> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(LenKey::Local(id.0)),
        HirExprKind::Param(id) => Some(LenKey::Param(id.0)),
        _ => None,
    }
}

/// Statically-known integer range `[lo, hi[`. Exclusive on `hi` to
/// match the `0..n` for-of convention.
///
/// `None` on either side means "unknown" — a one-sided range still
/// helps narrow some checks but cannot prove `is_valid_index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IntRange {
    pub lo: Option<i128>,
    pub hi: Option<i128>,
}

impl IntRange {
    /// The singleton `[v, v+1)`. Test-only since the inference builds its
    /// singletons in the kernel domain (`Interval::constant`); it stays because it
    /// is the readable spelling of an exact expectation.
    #[cfg(test)]
    pub(crate) fn exact(v: i128) -> Self {
        Self {
            lo: Some(v),
            // `None` upper is read as "unknown upper" by every
            // consumer, so the singleton at `i64::MAX` degrades to a
            // one-sided range rather than overflowing.
            hi: v.checked_add(1),
        }
    }

    pub(crate) fn from_range(lo: i128, hi: i128) -> Self {
        Self {
            lo: Some(lo),
            hi: Some(hi),
        }
    }

    pub(crate) fn unknown() -> Self {
        Self { lo: None, hi: None }
    }

    /// This range as the kernel's closed interval — the **one** place the
    /// half-open convention is translated.
    ///
    /// `hi` is exclusive here and inclusive there, so the upper endpoint loses
    /// one. The subtraction is done in `i128`, where no `i64` bound can overflow
    /// it, which is the first thing the kernel domain buys: an endpoint that
    /// cannot be represented saturates to an infinity instead of wrapping into a
    /// tighter bound than the truth.
    pub(crate) fn to_interval(&self) -> Interval {
        let lo = self.lo.unwrap_or(NEG_INF);
        let hi = self.hi.map_or(POS_INF, |h| h - 1);
        // `Interval::range` normalises: `lo > hi` after the decrement means an
        // empty half-open range, which is ⊥.
        Interval::range(lo, hi)
    }

    /// The half-open range of a kernel interval — the inverse translation.
    ///
    /// Two answers degrade to "unknown" rather than to a number: ⊥, because an
    /// unreachable state is not a bound and this type has no way to say so, and
    /// an endpoint outside `i64`, because clamping it would state a bound the
    /// value does not respect. Both directions lose an elision and neither can
    /// license one.
    pub(crate) fn from_interval(iv: Interval) -> Self {
        let Interval::Range { lo, hi } = iv else {
            return Self::unknown();
        };
        // The sentinels are tested before any arithmetic touches them: `+∞` *is*
        // `i128::MAX`, so turning the inclusive bound back into an exclusive one
        // would overflow on the very value that means "no bound". The saturating
        // endpoint arithmetic lives inside the kernel; a conversion at its edge
        // has to name the sentinels itself.
        Self {
            lo: (lo != NEG_INF).then_some(lo),
            hi: (hi != POS_INF).then(|| hi.checked_add(1)).flatten(),
        }
    }
}

/// Per-binding range table over a [`ScopeStack`] so `if` / `for-of`
/// frames propagate constraints without leaking them to siblings. The
/// frame-stack mechanism lives in the kernel; this type adds the
/// range-specific narrowing ([`BoundsScope::narrow_local`] tightens the
/// binding through a kernel interval narrowing, seeding a fresh top-frame
/// entry from ⊤ on a miss).
#[derive(Debug, Default)]
pub(crate) struct BoundsScope {
    scope: ScopeStack<u32, IntRange>,
    /// Index local (`.0`) → the array place its value is strictly below.
    /// The symbolic sibling of `scope`: `scope` proves `lo <= i < hi` for
    /// constant bounds, `len_bound` proves `i < length(place)` when the
    /// upper bound is a runtime `.length`. Both frames move in lockstep
    /// through [`Self::push`] / [`Self::pop`] so a narrowing never leaks
    /// past its `if` / loop scope.
    len_bound: ScopeStack<u32, LenKey>,
}

impl BoundsScope {
    pub(crate) fn new() -> Self {
        Self {
            scope: ScopeStack::new(),
            len_bound: ScopeStack::new(),
        }
    }

    pub(crate) fn push(&mut self) {
        self.scope.push();
        self.len_bound.push();
    }

    pub(crate) fn pop(&mut self) {
        self.scope.pop();
        self.len_bound.pop();
    }

    /// Number of frames currently on the stack. For tests that need
    /// to assert push / pop symmetry on lowering helpers.
    #[cfg(test)]
    pub(crate) fn frame_count(&self) -> usize {
        self.scope.depth()
    }

    /// Record a range for `id` in the top frame. Overwrites any
    /// shadowed range from a parent frame within this scope.
    pub(crate) fn bind_local(&mut self, id: LocalId, range: IntRange) {
        self.scope.insert(id.0, range);
    }

    /// Tighten `id`'s recorded range by a kernel narrowing.
    ///
    /// The caller names the *predicate* (`narrow_lt`, `narrow_ge`, …) and the
    /// kernel decides what it does to the endpoints — including the saturation a
    /// hand-written version has to remember: `i <= n` needs `n + 1` as an
    /// exclusive upper, which overflows at `i64::MAX`, and an over-narrowed `hi`
    /// there would elide a bounds check the value needs.
    ///
    /// A local with no entry starts from ⊤, so a first constraint seeds a
    /// one-sided range exactly as a fresh binding did.
    pub(crate) fn narrow_local(
        &mut self,
        id: LocalId,
        narrowing: impl FnOnce(Interval) -> Interval,
    ) {
        let existing = self.scope.get(&id.0);
        let had_entry = existing.is_some();
        let current = existing.map_or_else(Interval::top, |r| r.to_interval());
        let next = IntRange::from_interval(narrowing(current));
        // An entry that asserts nothing is not recorded: `range_of` returning
        // `Some` must mean something is known, and `i != 7` against an unrecorded
        // local narrows ⊤ to ⊤. An *existing* entry is overwritten even by an
        // unknown, because that is how a contradiction (`i >= 10 && i < 5`) erases
        // the bound it contradicts instead of leaving half of it standing.
        if had_entry || next != IntRange::unknown() {
            self.scope.insert(id.0, next);
        }
    }

    /// Look up `id` from innermost frame outward. `None` if no
    /// frame ever bound or constrained it.
    pub(crate) fn range_of(&self, id: LocalId) -> Option<IntRange> {
        self.scope.get(&id.0).cloned()
    }

    /// Drop every range fact about `id` across all frames — called when
    /// `id` is reassigned. The narrowing proven from an earlier
    /// `if (id < N)` no longer describes `id`'s new value, so leaving it
    /// in place would let `if (i >= 0 && i < n) { i = k; a[i] }` elide
    /// `a[i]` against the stale `[0, n)` range — a silent out-of-bounds.
    /// The invalidating write can sit in an inner frame while the proof
    /// lives in an outer one, so the clear spans every frame.
    ///
    /// Reassignment invalidates in **both** directions: `id`'s own numeric
    /// range and length bound go (it holds a new value), and every *other*
    /// index whose length bound was `length(id)` goes too — `id` was the
    /// array, and its new binding may be shorter, so a proof built on its
    /// former length is stale.
    pub(crate) fn invalidate_local(&mut self, id: LocalId) {
        self.scope.remove_all(&id.0);
        self.len_bound.remove_all(&id.0);
        self.len_bound
            .retain(|_idx, key| *key != LenKey::Local(id.0));
    }

    /// Invalidate every bounds fact tied to a place whose address was just
    /// taken (`&x`): the pointer is an opaque mutation channel this
    /// value-blind pass cannot follow, so any range or length proof about
    /// `x` — or any index bounded by `length(x)` — is dropped. Mirrors the
    /// `range` interpreter's address-of poisoning at lowering time. For a
    /// `Local` place its own numeric range and index bound go too; for a
    /// `Param` (never numerically narrowed here) only the dependent length
    /// bounds are cleared.
    pub(crate) fn invalidate_place_key(&mut self, key: LenKey) {
        if let LenKey::Local(id) = key {
            self.scope.remove_all(&id);
            self.len_bound.remove_all(&id);
        }
        self.len_bound.retain(|_idx, k| *k != key);
    }

    /// Record that index local `idx` is strictly below `length(key)` — the
    /// symbolic upper bound propagated from `i < arr.length` or a
    /// `0..arr.length` induction range.
    pub(crate) fn bind_len_bound(&mut self, idx: LocalId, key: LenKey) {
        self.len_bound.insert(idx.0, key);
    }

    /// The array place `idx` was proven strictly below, if any.
    pub(crate) fn len_bound_of(&self, idx: LocalId) -> Option<LenKey> {
        self.len_bound.get(&idx.0).copied()
    }

    /// Drop every symbolic length bound. Called when lowering any
    /// expression that can run arbitrary code (a call, constructor,
    /// `await`, `spawn`): the callee may reallocate or shrink an array
    /// whose length a bound relies on, and this pass does not track which.
    /// Clearing all of them is the conservative choice — an access after
    /// the call falls back to the runtime guard. Numeric ranges are
    /// untouched: a call cannot change an integer local's value.
    pub(crate) fn clear_len_bounds(&mut self) {
        self.len_bound.retain(|_idx, _key| false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_makes_singleton_range() {
        let r = IntRange::exact(7);
        assert_eq!(r.lo, Some(7));
        assert_eq!(r.hi, Some(8));
    }

    /// The singleton at `i64::MAX` is a real singleton.
    ///
    /// `hi = v + 1` is one past the widest signed maximum, which the range now
    /// carries exactly; it used to overflow and degrade to a one-sided range,
    /// losing the upper half of a bound the program had proven.
    #[test]
    fn test_exact_i64_max_is_a_closed_singleton() {
        let r = IntRange::exact(i128::from(i64::MAX));
        assert_eq!(r.lo, Some(i128::from(i64::MAX)));
        assert_eq!(r.hi, Some(i128::from(i64::MAX) + 1));
    }

    /// A narrowing tightens the recorded range in place and leaves the other
    /// end alone — `i < 10` against `[0, 100)` keeps the proven `lo`.
    #[test]
    fn scope_narrow_local_tightens_existing() {
        let mut s = BoundsScope::new();
        let id = LocalId::new(0);
        s.bind_local(id, IntRange::from_range(0, 100));
        s.narrow_local(id, |iv| iv.narrow_lt(Interval::constant(10)));
        let r = s.range_of(id).unwrap();
        assert_eq!(r.hi, Some(10));
        assert_eq!(r.lo, Some(0));
    }

    /// A local with no entry starts from ⊤, so a first constraint seeds a
    /// one-sided range rather than being dropped.
    #[test]
    fn scope_narrow_local_seeds_an_unrecorded_local() {
        let mut s = BoundsScope::new();
        let id = LocalId::new(4);
        s.narrow_local(id, |iv| iv.narrow_ge(Interval::constant(3)));
        let r = s.range_of(id).unwrap();
        assert_eq!((r.lo, r.hi), (Some(3), None));
    }

    #[test]
    fn invalidate_local_drops_range_across_frames() {
        // A range proven in an outer frame must be dropped even when the
        // invalidating reassignment happens in an inner frame — otherwise
        // an `a[i]` after `i = k` would elide against the stale range.
        let mut s = BoundsScope::new();
        let id = LocalId::new(0);
        s.bind_local(id, IntRange::from_range(0, 4));
        s.push();
        s.invalidate_local(id);
        assert!(s.range_of(id).is_none());
        s.pop();
        assert!(s.range_of(id).is_none());
    }

    #[test]
    fn scope_pop_drops_frame_constraints() {
        let mut s = BoundsScope::new();
        let id = LocalId::new(0);
        s.push();
        s.bind_local(id, IntRange::exact(3));
        s.pop();
        assert!(s.range_of(id).is_none());
    }

    #[test]
    fn len_bound_survives_pop_only_within_frame() {
        // A length bound recorded in an inner frame is dropped on pop,
        // like the numeric range — both stacks move in lockstep.
        let mut s = BoundsScope::new();
        s.push();
        s.bind_len_bound(LocalId::new(1), LenKey::Local(0));
        assert_eq!(s.len_bound_of(LocalId::new(1)), Some(LenKey::Local(0)));
        s.pop();
        assert_eq!(s.len_bound_of(LocalId::new(1)), None);
    }

    #[test]
    fn clear_len_bounds_leaves_numeric_range() {
        // A call drops length bounds but not integer ranges (a call
        // cannot change an integer local's value).
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(1), IntRange::from_range(0, 4));
        s.bind_len_bound(LocalId::new(1), LenKey::Local(0));
        s.clear_len_bounds();
        assert_eq!(s.len_bound_of(LocalId::new(1)), None);
        assert_eq!(
            s.range_of(LocalId::new(1)),
            Some(IntRange::from_range(0, 4))
        );
    }
}
