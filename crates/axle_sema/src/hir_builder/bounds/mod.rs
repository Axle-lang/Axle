//! Compile-time bounds inference for array index access.
//!
//! "Bounds" here means **integer-interval** bounds (`[lo, hi[` value
//! ranges) for bounds-check elision — NOT generic **trait bounds**
//! (`K: Hashable`), which are a wholly distinct concept resolved in
//! `stdlib_class::instantiate::bounds` (E0601).
//!
//! `IntRange` tracks `[lo, hi[` (exclusive on `hi`) per local. Either
//! bound may be `None` — read as "unknown lower / upper". A range
//! that has both ends and lies within `[0, len[` proves an
//! `arr[idx]` is in-bounds.
//!
//! `BoundsScope` is a stack of frames, like `ScopeEnv` for
//! identifiers — pushed on `if` / `for-of` entry, popped on exit.
//! Constraints from a condition only apply inside the corresponding
//! frame.
//!
//! The two pieces are consumed by:
//! - [`crate::hir_builder::expr::collections::index_access`] for the
//!   actual `arr[idx]` proof.
//! - [`crate::hir_builder::stmt::loops`] to pin a `for-of` induction
//!   variable's range.
//! - [`crate::hir_builder::stmt::if_stmt`] to push then-branch
//!   constraints.
//! - [`crate::hir_builder::stmt::var_decl`] to bind constant locals.

pub mod infer;
pub mod propagate;

use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, LocalId};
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

/// Run the index-access bounds check against a statically-sized
/// receiver. Shared by `expr::collections::index_access` (rvalue
/// reads) and `expr::lvalue::convert` (writes through `arr[i] = …`)
/// so both surfaces enforce the same compile-time guarantees.
///
/// Emits hard errors only for *provably* bad accesses (literal
/// out-of-range, for-of range overflow, provably-negative index).
/// Unprovable indices are accepted silently — a strict-mode bounds
/// check would reject realistic loops that mutate the index, so the
/// "needs an `if` guard" diagnostic is intentionally not emitted: an
/// unprovable index is accepted and left to the runtime guard
/// (`BoundsCheckPolicy::Checked`).
///
/// Also returns the [`BoundsCheckPolicy`] codegen reads to decide
/// whether to emit the runtime guard: `Elided` when `0 ≤ idx < N` is
/// provable against a statically-known length, else `Checked` (the
/// conservative default — codegen guards a static-length receiver and
/// emits a bare GEP for a dynamic receiver). This is the only point the
/// `BoundsScope` range info is live, so the policy is finalised here at
/// lowering rather than in a later analysis pass.
pub(crate) fn check_index_access(
    receiver: &HirExpr,
    idx: &HirExpr,
    scope: &BoundsScope,
    errors: &mut Vec<SemanticError>,
    span: Span,
) -> axle_hir::BoundsCheckPolicy {
    use axle_hir::BoundsCheckPolicy;
    // Receiver-shape gating: only `Array<T, ?>` participates. Static
    // sizes get the full upper-bound check; dynamic sizes still get
    // the negative-index check (`arr[-1]` is wrong regardless of the
    // runtime length). Non-array receivers fall through to the
    // codegen index lowering with no compile-time guarantee.
    let static_len = match &receiver.ty {
        HirType::Array {
            size: axle_hir::ArraySize::Static(n),
            ..
        } => Some(*n),
        HirType::Array {
            size: axle_hir::ArraySize::Dynamic,
            ..
        } => None,
        // Non-array receiver: codegen never emits the typed `[N x T]`
        // guard for it, so the policy is moot — `Checked` is harmless.
        _ => return BoundsCheckPolicy::Checked,
    };
    // Dynamic array: no static length to compare against, but a symbolic
    // `i < length(arr)` proof (from `0..arr.length` or an `i < arr.length`
    // guard) plus a proven non-negative `i` elides the runtime guard.
    if static_len.is_none() && proves_len_bound(receiver, idx, scope) {
        return BoundsCheckPolicy::Elided;
    }
    // `IntRange` is `[lo, hi)` (exclusive on `hi`), so the in-bounds
    // proof is `lo >= 0 && hi <= n`.
    let r = infer::infer_range(idx, scope);
    // An empty range (`lo >= hi`) comes from dead code: an inverted
    // `for i in 5..2`, or contradictory narrowing (`i >= 10 && i < 5`).
    // The body never runs, so prove nothing and disprove nothing —
    // collapse to "unknown" so neither a spurious E0293 fires nor an
    // elision is decided on a range that violates its own `[lo, hi[`
    // invariant. This single guard covers every empty-range provenance.
    let r = match (r.lo, r.hi) {
        (Some(lo), Some(hi)) if lo >= hi => IntRange::unknown(),
        _ => r,
    };
    match (r.lo, r.hi, static_len) {
        (Some(lo), _, _) if lo < 0 => {
            errors.push(SemanticError::index_negative(span));
            BoundsCheckPolicy::Checked
        }
        // Out of bounds when the (exclusive) top `hi` exceeds the length.
        // Tested in the unsigned domain — `hi` is already `>= 0` here (a
        // negative `lo < hi` is caught above, an empty range collapsed to
        // unknown), so `hi as u64` is exact and a length past `i64::MAX`
        // can't wrap `n as i64` negative into a false positive. A separate
        // `lo >= n` term is redundant: `lo < hi <= n` already implies
        // `lo < n`.
        (Some(lo), Some(hi), Some(n)) if (hi as u64) > n => {
            errors.push(SemanticError::index_out_of_bounds(lo, hi, n, span));
            BoundsCheckPolicy::Checked
        }
        // The mirror: `lo >= 0` (guaranteed above) and `hi <= n` in the
        // same unsigned domain proves every access in range — elide.
        (Some(lo), Some(hi), Some(n)) if lo >= 0 && (hi as u64) <= n => BoundsCheckPolicy::Elided,
        // Static array with an unprovable index → codegen guards it.
        // Dynamic array → codegen emits the bare GEP today.
        _ => BoundsCheckPolicy::Checked,
    }
}

/// Whether the scope proves `0 <= idx < length(receiver)` for a dynamic
/// array — the condition to elide its runtime bounds guard.
///
/// Both halves are required and both are soundness-critical:
/// - `idx` is a bare `Local(i)` whose symbolic bound is exactly this
///   receiver's place (`len_bound_of(i) == len_key_of(receiver)`), so
///   `i < length(receiver)` holds; and
/// - `i`'s numeric range proves `lo >= 0`, so the index is non-negative
///   (the runtime guard's `icmp uge` would otherwise catch a negative `i`
///   reinterpreted as a huge unsigned value).
///
/// Anything less — a computed index, an unranged `i`, a length bound
/// against a *different* array — fails the proof and the guard stays.
fn proves_len_bound(receiver: &HirExpr, idx: &HirExpr, scope: &BoundsScope) -> bool {
    let HirExprKind::Local(i) = &idx.kind else {
        return false;
    };
    let (Some(bound), Some(recv_key)) = (scope.len_bound_of(*i), len_key_of(receiver)) else {
        return false;
    };
    if bound != recv_key {
        return false;
    }
    matches!(scope.range_of(*i), Some(r) if matches!(r.lo, Some(lo) if lo >= 0))
}

/// Statically-known integer range `[lo, hi[`. Exclusive on `hi` to
/// match the `0..n` for-of convention.
///
/// `None` on either side means "unknown" — a one-sided range still
/// helps narrow some checks but cannot prove `is_valid_index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IntRange {
    pub lo: Option<i64>,
    pub hi: Option<i64>,
}

impl IntRange {
    pub(crate) fn exact(v: i64) -> Self {
        Self {
            lo: Some(v),
            // `None` upper is read as "unknown upper" by every
            // consumer, so the singleton at `i64::MAX` degrades to a
            // one-sided range rather than overflowing.
            hi: v.checked_add(1),
        }
    }

    pub(crate) fn from_range(lo: i64, hi: i64) -> Self {
        Self {
            lo: Some(lo),
            hi: Some(hi),
        }
    }

    pub(crate) fn unknown() -> Self {
        Self { lo: None, hi: None }
    }
}

/// Per-binding range table over a [`ScopeStack`] so `if` / `for-of`
/// frames propagate constraints without leaking them to siblings. The
/// frame-stack mechanism lives in the kernel; this type adds the
/// range-specific narrowing (`constrain_hi`/`constrain_lo` tighten the
/// innermost binding in place via [`ScopeStack::get_mut`], seeding a
/// fresh top-frame entry on a miss).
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

    /// Tighten the upper bound of `id` (used when `propagate` sees
    /// `i < N`). Tightens the innermost binding in place; on a miss,
    /// seeds a fresh entry in the top frame.
    pub(crate) fn constrain_hi(&mut self, id: LocalId, hi: i64) {
        if let Some(r) = self.scope.get_mut(&id.0) {
            r.hi = Some(r.hi.map(|e| e.min(hi)).unwrap_or(hi));
        } else {
            self.scope.insert(
                id.0,
                IntRange {
                    lo: None,
                    hi: Some(hi),
                },
            );
        }
    }

    /// Symmetric to `constrain_hi` for `i >= N` / `i > N`.
    pub(crate) fn constrain_lo(&mut self, id: LocalId, lo: i64) {
        if let Some(r) = self.scope.get_mut(&id.0) {
            r.lo = Some(r.lo.map(|e| e.max(lo)).unwrap_or(lo));
        } else {
            self.scope.insert(
                id.0,
                IntRange {
                    lo: Some(lo),
                    hi: None,
                },
            );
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

    #[test]
    fn test_exact_i64_max_yields_unknown_hi() {
        // `hi = v + 1` overflows at `i64::MAX`; the singleton degrades
        // to a one-sided range (`hi == None`) rather than panicking.
        let r = IntRange::exact(i64::MAX);
        assert_eq!(r.lo, Some(i64::MAX));
        assert_eq!(r.hi, None);
    }

    #[test]
    fn scope_constrain_tightens_existing() {
        let mut s = BoundsScope::new();
        let id = LocalId::new(0);
        s.bind_local(id, IntRange::from_range(0, 100));
        s.constrain_hi(id, 10);
        let r = s.range_of(id).unwrap();
        assert_eq!(r.hi, Some(10));
        assert_eq!(r.lo, Some(0));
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

    use axle_hir::{ArraySize, BoundsCheckPolicy, HirExprKind, HirNodeId};

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn static_arr(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(n),
        }
    }

    /// A receiver expression of a given type — the array being indexed.
    /// Its place is `Local(0)`, so a length bound recorded against
    /// `LenKey::Local(0)` links to it.
    fn recv_of(ty: &HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn dyn_arr() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    /// Run `check_index_access` and return `(policy, error_count)`.
    fn run(recv: &HirType, idx: &HirExpr, scope: &BoundsScope) -> (BoundsCheckPolicy, usize) {
        let mut errs = Vec::new();
        let p = check_index_access(&recv_of(recv), idx, scope, &mut errs, Span::dummy());
        (p, errs.len())
    }

    #[test]
    fn literal_in_range_is_elided() {
        let (p, n) = run(&static_arr(4), &lit(2), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Elided);
        assert_eq!(n, 0);
    }

    #[test]
    fn induction_range_in_bounds_is_elided() {
        // `i ∈ [0, 4)` against `i32[4]` — provably safe.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(0, 4));
        let (p, n) = run(&static_arr(4), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Elided);
        assert_eq!(n, 0);
    }

    #[test]
    fn unknown_local_is_checked_without_error() {
        let (p, n) = run(&static_arr(4), &local(0), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn literal_out_of_range_is_checked_and_errors() {
        // E0293 still fires; policy is moot (hard error aborts build).
        let (p, n) = run(&static_arr(4), &lit(5), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 1);
    }

    #[test]
    fn negative_literal_is_checked_and_errors() {
        // E0294 still fires.
        let (p, n) = run(&static_arr(4), &lit(-1), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 1);
    }

    #[test]
    fn dynamic_array_unknown_index_is_checked_without_error() {
        // No static length → `Checked`; codegen emits the bare GEP for
        // a dynamic receiver. No diagnostic.
        let (p, n) = run(&dyn_arr(), &local(0), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    /// Bind `i` (`Local(1)`) below `length(arr)` where `arr` is the
    /// receiver's place (`Local(0)`), with `i >= 0`. Mirrors
    /// `for i in 0..arr.length { arr[i] }`.
    fn scope_with_len_bound() -> BoundsScope {
        let mut s = BoundsScope::new();
        s.bind_local(
            LocalId::new(1),
            IntRange {
                lo: Some(0),
                hi: None,
            },
        );
        s.bind_len_bound(LocalId::new(1), LenKey::Local(0));
        s
    }

    #[test]
    fn dynamic_array_with_len_bound_and_nonneg_index_is_elided() {
        let (p, n) = run(&dyn_arr(), &local(1), &scope_with_len_bound());
        assert_eq!(p, BoundsCheckPolicy::Elided);
        assert_eq!(n, 0);
    }

    #[test]
    fn dynamic_array_len_bound_against_other_array_is_checked() {
        // `i < length(other)` proves nothing about `this[i]` — the bound
        // is keyed to `Local(0)` but the receiver here is `Local(5)`.
        let s = scope_with_len_bound();
        let other = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            dyn_arr(),
            HirExprKind::Local(LocalId::new(5)),
        );
        let mut errs = Vec::new();
        let p = check_index_access(&other, &local(1), &s, &mut errs, Span::dummy());
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn dynamic_array_len_bound_without_nonneg_lower_is_checked() {
        // `i < length(arr)` alone does not prove `i >= 0`; a negative `i`
        // reinterpreted unsigned would slip past. Without the lower bound
        // the guard must stay.
        let mut s = BoundsScope::new();
        s.bind_len_bound(LocalId::new(1), LenKey::Local(0));
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn clear_len_bounds_reinstates_the_guard() {
        let mut s = scope_with_len_bound();
        s.clear_len_bounds();
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn invalidate_array_local_drops_dependent_len_bound() {
        // Reassigning the array (`Local(0)`) invalidates `i`'s bound
        // against its length even though the *index* was untouched.
        let mut s = scope_with_len_bound();
        s.invalidate_local(LocalId::new(0));
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn address_of_index_poisons_its_len_bound() {
        // `&i` (index `Local(1)`) opens an opaque mutation channel, so the
        // proof `i < length(arr)` must be dropped — `arr[i]` re-guards.
        let mut s = scope_with_len_bound();
        s.invalidate_place_key(LenKey::Local(1));
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn address_of_array_param_poisons_dependent_len_bound() {
        // `&arr` where `arr` is a param place: the length may change
        // through the pointer, so every index bounded by it re-guards.
        let mut s = BoundsScope::new();
        s.bind_local(
            LocalId::new(1),
            IntRange {
                lo: Some(0),
                hi: None,
            },
        );
        s.bind_len_bound(LocalId::new(1), LenKey::Param(3));
        s.invalidate_place_key(LenKey::Param(3));
        // Receiver is the param array `Param(3)`.
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            dyn_arr(),
            HirExprKind::Param(axle_hir::ParamId::new(3)),
        );
        let mut errs = Vec::new();
        let p = check_index_access(&recv, &local(1), &s, &mut errs, Span::dummy());
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn non_array_receiver_is_checked_without_error() {
        let (p, n) = run(&HirType::I32, &local(0), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn test_check_index_access_empty_range_is_checked_without_error() {
        // An inverted/empty pinned range (`lo >= hi`, from `for i in
        // 5..2` or contradictory narrowing) is dead code: no spurious
        // E0293, no elision, just the conservative `Checked`.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(5, 2));
        let (p, n) = run(&static_arr(6), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn test_check_index_access_empty_range_small_array_no_false_oob() {
        // Same inverted range against a smaller array must NOT raise the
        // out-of-bounds error (the bug the empty-range guard closes).
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(5, 2));
        let (p, n) = run(&static_arr(4), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn test_check_index_access_degenerate_equal_range_is_checked() {
        // `lo == hi` is the canonical empty range (zero-width): unknown.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(3, 3));
        let (p, n) = run(&static_arr(8), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }
}
