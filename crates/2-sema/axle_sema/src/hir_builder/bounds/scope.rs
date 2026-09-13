//! The flow-sensitive state the bounds check reads: per-binding integer
//! ranges and symbolic length bounds, held on a frame stack.
//!
//! [`BoundsScope`] pairs two [`ScopeStack`] frames that move in lockstep,
//! both keyed on a [`PlaceKey`]:
//! - `scope` — a numeric [`IntRange`] (`if (i < N)` narrowing, `for-of`
//!   induction pinning). Proves `lo <= i < hi` for constant `N`.
//! - `len_bound` — an index's symbolic upper bound, a [`PlaceKey`] naming
//!   the array whose `.length` bounds it. Proves `i < length(place)` when
//!   the upper bound is a runtime length, which a numeric range cannot
//!   express.
//!
//! Both frames are pushed on `if` / loop entry and popped on exit, so a
//! narrowing never leaks to a sibling or parent scope. Reassignment /
//! address-of invalidation clears the stale facts
//! ([`BoundsScope::invalidate_place`]); [`super::check_index_access`] reads
//! them to pick the policy.

use axle_hir::{HirExpr, HirExprKind, LocalId};

use axle_sema_kernel::interval::{Interval, NEG_INF, POS_INF};
use axle_sema_kernel::scope::ScopeStack;

/// Identity of a *binding* — the subject of a range narrowing, and the
/// array whose `.length` bounds an index.
///
/// Both halves of the scope key on it, and that is what lets a parameter
/// carry a proof: `while (n > 0)` over a parameter is the same fact as over
/// a local, and the sibling scopes (`NullKey`, `TypeKey`) have always said
/// so. Two occurrences of one place (the `arr` in `0..arr.length` and the
/// `arr` in `arr[i]`) map to the same key, which is how the elision links an
/// index's proven upper bound to the array it indexes.
///
/// Only bindings whose value is stable between the proof and the use are
/// representable: a plain `Local` / `Param`. A field / index / call receiver
/// yields `None` — no key, so no proof and the access stays guarded —
/// because following one needs the alias reasoning this pass does not
/// attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PlaceKey {
    Local(u32),
    Param(u32),
}

impl PlaceKey {
    /// The key of a local, for the sites that hold a [`LocalId`] and no
    /// expression to read it from.
    pub(crate) fn local(id: LocalId) -> Self {
        PlaceKey::Local(id.0)
    }
}

/// The [`PlaceKey`] of a place expression, or `None` when it is not a bare
/// binding (see [`PlaceKey`]).
pub(crate) fn place_key_of(expr: &HirExpr) -> Option<PlaceKey> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(PlaceKey::Local(id.0)),
        HirExprKind::Param(id) => Some(PlaceKey::Param(id.0)),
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
/// range-specific narrowing ([`BoundsScope::narrow_place`] tightens the
/// binding through a kernel interval narrowing, seeding a fresh top-frame
/// entry from ⊤ on a miss).
#[derive(Debug, Default)]
pub(crate) struct BoundsScope {
    scope: ScopeStack<PlaceKey, IntRange>,
    /// Index place → the array place its value is strictly below.
    /// The symbolic sibling of `scope`: `scope` proves `lo <= i < hi` for
    /// constant bounds, `len_bound` proves `i < length(place)` when the
    /// upper bound is a runtime `.length`. Both frames move in lockstep
    /// through [`Self::push`] / [`Self::pop`] so a narrowing never leaks
    /// past its `if` / loop scope.
    len_bound: ScopeStack<PlaceKey, PlaceKey>,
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

    /// Record a range for `key` in the top frame. Overwrites any
    /// shadowed range from a parent frame within this scope.
    pub(crate) fn bind_place(&mut self, key: PlaceKey, range: IntRange) {
        self.scope.insert(key, range);
    }

    /// Tighten `key`'s recorded range by a kernel narrowing.
    ///
    /// The caller names the *predicate* (`narrow_lt`, `narrow_ge`, …) and the
    /// kernel decides what it does to the endpoints — including the saturation a
    /// hand-written version has to remember: `i <= n` needs `n + 1` as an
    /// exclusive upper, which overflows at `i64::MAX`, and an over-narrowed `hi`
    /// there would elide a bounds check the value needs.
    ///
    /// A binding with no entry starts from ⊤, so a first constraint seeds a
    /// one-sided range exactly as a fresh binding did.
    pub(crate) fn narrow_place(
        &mut self,
        key: PlaceKey,
        narrowing: impl FnOnce(Interval) -> Interval,
    ) {
        let existing = self.scope.get(&key);
        let had_entry = existing.is_some();
        let current = existing.map_or_else(Interval::top, |r| r.to_interval());
        let next = IntRange::from_interval(narrowing(current));
        // An entry that asserts nothing is not recorded: `range_of` returning
        // `Some` must mean something is known, and `i != 7` against an unrecorded
        // binding narrows ⊤ to ⊤. An *existing* entry is overwritten even by an
        // unknown, because that is how a contradiction (`i >= 10 && i < 5`) erases
        // the bound it contradicts instead of leaving half of it standing.
        if had_entry || next != IntRange::unknown() {
            self.scope.insert(key, next);
        }
    }

    /// Look up `key` from innermost frame outward. `None` if no
    /// frame ever bound or constrained it.
    pub(crate) fn range_of(&self, key: PlaceKey) -> Option<IntRange> {
        self.scope.get(&key).cloned()
    }

    /// Drop every bounds fact tied to `key`, across all frames.
    ///
    /// The one invalidation door, and it serves both writers: a reassignment
    /// (`x = …`) and an address-of (`&x`, an opaque mutation channel this
    /// value-blind pass cannot follow). They ask for the same thing, so they
    /// get the same answer — a proof about `x` is stale either way, and the
    /// invalidating write can sit in an inner frame while the proof lives in
    /// an outer one, hence the clear spans every frame.
    ///
    /// It cuts in **both** directions: `key`'s own numeric range and length
    /// bound go (it holds a new value), and every *other* index whose length
    /// bound was `length(key)` goes too — `key` was the array, and its new
    /// binding may be shorter, so a proof built on its former length is stale.
    ///
    /// Missing an invalidation is the unsound direction: without it,
    /// `if (i >= 0 && i < n) { i = k; a[i] }` elides `a[i]` against the stale
    /// `[0, n)`. A spurious one only costs an elision.
    pub(crate) fn invalidate_place(&mut self, key: PlaceKey) {
        self.scope.remove_all(&key);
        self.len_bound.remove_all(&key);
        self.len_bound.retain(|_idx, k| *k != key);
    }

    /// Record that index `idx` is strictly below `length(key)` — the
    /// symbolic upper bound propagated from `i < arr.length` or a
    /// `0..arr.length` induction range.
    pub(crate) fn bind_len_bound(&mut self, idx: PlaceKey, key: PlaceKey) {
        self.len_bound.insert(idx, key);
    }

    /// The array place `idx` was proven strictly below, if any.
    pub(crate) fn len_bound_of(&self, idx: PlaceKey) -> Option<PlaceKey> {
        self.len_bound.get(&idx).copied()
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
    /// `hi = v + 1` is one past the widest signed maximum, and the range
    /// carries it exactly. An overflow there degrades to a one-sided range and
    /// loses the upper half of a bound the program has proven.
    #[test]
    fn test_exact_i64_max_is_a_closed_singleton() {
        let r = IntRange::exact(i128::from(i64::MAX));
        assert_eq!(r.lo, Some(i128::from(i64::MAX)));
        assert_eq!(r.hi, Some(i128::from(i64::MAX) + 1));
    }

    /// A narrowing tightens the recorded range in place and leaves the other
    /// end alone — `i < 10` against `[0, 100)` keeps the proven `lo`.
    #[test]
    fn scope_narrow_place_tightens_existing() {
        let mut s = BoundsScope::new();
        let k = PlaceKey::Local(0);
        s.bind_place(k, IntRange::from_range(0, 100));
        s.narrow_place(k, |iv| iv.narrow_lt(Interval::constant(10)));
        let r = s.range_of(k).unwrap();
        assert_eq!(r.hi, Some(10));
        assert_eq!(r.lo, Some(0));
    }

    /// A binding with no entry starts from ⊤, so a first constraint seeds a
    /// one-sided range rather than being dropped.
    #[test]
    fn scope_narrow_place_seeds_an_unrecorded_binding() {
        let mut s = BoundsScope::new();
        let k = PlaceKey::Local(4);
        s.narrow_place(k, |iv| iv.narrow_ge(Interval::constant(3)));
        let r = s.range_of(k).unwrap();
        assert_eq!((r.lo, r.hi), (Some(3), None));
    }

    /// A parameter carries a range like a local, and a local and a parameter
    /// with the same numeric id are different bindings.
    ///
    /// The second half is what the key exists for: before it, both halves of
    /// the scope were keyed on a bare `u32` and a parameter had no entry at
    /// all. Collapsing the two would answer a question about `Param(0)` with
    /// a proof about `Local(0)`.
    #[test]
    fn test_a_parameter_carries_its_own_range() {
        let mut s = BoundsScope::new();
        s.narrow_place(PlaceKey::Param(0), |iv| iv.narrow_gt(Interval::constant(0)));
        assert_eq!(s.range_of(PlaceKey::Param(0)).unwrap().lo, Some(1));
        assert!(
            s.range_of(PlaceKey::Local(0)).is_none(),
            "a local and a parameter numbered alike are two bindings"
        );
    }

    #[test]
    fn invalidate_place_drops_range_across_frames() {
        // A range proven in an outer frame must be dropped even when the
        // invalidating reassignment happens in an inner frame — otherwise
        // an `a[i]` after `i = k` would elide against the stale range.
        let mut s = BoundsScope::new();
        let k = PlaceKey::Local(0);
        s.bind_place(k, IntRange::from_range(0, 4));
        s.push();
        s.invalidate_place(k);
        assert!(s.range_of(k).is_none());
        s.pop();
        assert!(s.range_of(k).is_none());
    }

    /// A parameter's range dies on the write, which is the half that makes
    /// narrowing one sound at all: `while (n > 0) { … n = n / 10; }` proves
    /// `n > 0` at the top and nothing after the assignment.
    #[test]
    fn test_invalidate_place_drops_a_parameter_range() {
        let mut s = BoundsScope::new();
        let k = PlaceKey::Param(0);
        s.bind_place(k, IntRange::from_range(1, 100));
        s.invalidate_place(k);
        assert!(s.range_of(k).is_none());
    }

    #[test]
    fn scope_pop_drops_frame_constraints() {
        let mut s = BoundsScope::new();
        let k = PlaceKey::Local(0);
        s.push();
        s.bind_place(k, IntRange::exact(3));
        s.pop();
        assert!(s.range_of(k).is_none());
    }

    #[test]
    fn len_bound_survives_pop_only_within_frame() {
        // A length bound recorded in an inner frame is dropped on pop,
        // like the numeric range — both stacks move in lockstep.
        let mut s = BoundsScope::new();
        let (idx, arr) = (PlaceKey::Local(1), PlaceKey::Local(0));
        s.push();
        s.bind_len_bound(idx, arr);
        assert_eq!(s.len_bound_of(idx), Some(arr));
        s.pop();
        assert_eq!(s.len_bound_of(idx), None);
    }

    #[test]
    fn clear_len_bounds_leaves_numeric_range() {
        // A call drops length bounds but not integer ranges (a call
        // cannot change an integer binding's value).
        let mut s = BoundsScope::new();
        let idx = PlaceKey::Local(1);
        s.bind_place(idx, IntRange::from_range(0, 4));
        s.bind_len_bound(idx, PlaceKey::Local(0));
        s.clear_len_bounds();
        assert_eq!(s.len_bound_of(idx), None);
        assert_eq!(s.range_of(idx), Some(IntRange::from_range(0, 4)));
    }
}
